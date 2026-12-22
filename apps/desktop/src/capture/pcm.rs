//! A03 · Un producteur sans attente et un convertisseur par piste et par intervalle.
//! Blocs entiers de 20 ms. L'horloge de réception et la position PCM restent distinctes.

use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::time::{Duration, Instant};

use super::parec;

pub const PERIOD: Duration = Duration::from_millis(20);
pub const RATE: usize = 16_000;
pub const FRAMES: usize = RATE / 50;
pub const CAPACITY: usize = 25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loss {
    Driver,
    Full,
    Invalid,
    Closed,
}

#[derive(Clone, Copy, Debug)]
pub struct Stamp {
    pub sequence: u64,
    pub start: Instant,
    pub received: Instant,
}

#[derive(Debug)]
pub struct Gap {
    pub stamp: Stamp,
    pub cause: Loss,
}

pub struct Block {
    pub stamp: Stamp,
    pub pcm: [i16; FRAMES],
    pub peak: f32,
}

type Raw = (Stamp, Box<[u8]>);

pub struct Input {
    bytes: usize,
    origin: Option<Instant>,
    sequence: u64,
    free: Receiver<Box<[u8]>>,
    send: SyncSender<Raw>,
}

pub struct Converter {
    recycle: SyncSender<Box<[u8]>>,
    receive: Receiver<Raw>,
    filter: Filter,
    channels: usize,
    mono: Vec<f32>,
}

/// La capacité inclut le bloc en cours de conversion. Les deux canaux font circuler les
/// mêmes allocations. Le producteur ne réserve plus de mémoire après l'initialisation.
pub fn queue(rate: usize, channels: usize, capacity: usize) -> Option<(Input, Converter)> {
    if !matches!(rate, 16_000 | 32_000 | 44_100 | 48_000)
        || !matches!(channels, 1 | 2)
        || !(1..=500).contains(&capacity)
    {
        return None;
    }
    let frames = rate / 50;
    let (send, receive) = mpsc::sync_channel(capacity);
    let (recycle, free) = mpsc::sync_channel(capacity);
    for _ in 0..capacity {
        recycle
            .try_send(vec![0; frames * channels * 4].into_boxed_slice())
            .ok()?;
    }
    Some((
        Input {
            bytes: frames * channels * 4,
            origin: None,
            sequence: 0,
            free,
            send,
        },
        Converter {
            recycle,
            receive,
            channels,
            filter: Filter::new(rate),
            mono: vec![0.0; frames],
        },
    ))
}

impl Input {
    /// None représente un trou explicite du pilote. Un bloc rempli de zéros reste du PCM.
    pub fn push(&mut self, received: Instant, samples: Option<&[u8]>) -> Result<(), Gap> {
        let origin = *self.origin.get_or_insert(received - PERIOD);
        let stamp = Stamp {
            sequence: self.sequence,
            start: origin + Duration::from_millis(self.sequence * 20),
            received,
        };
        self.sequence += 1;
        let error = |cause| Gap { stamp, cause };
        let samples = samples.ok_or_else(|| error(Loss::Driver))?;
        if samples.len() != self.bytes {
            return Err(error(Loss::Invalid));
        }
        let mut buffer = self.free.try_recv().map_err(|why| {
            error(match why {
                TryRecvError::Empty => Loss::Full,
                TryRecvError::Disconnected => Loss::Closed,
            })
        })?;
        buffer.copy_from_slice(samples);
        // Une allocation libre garantit une place dans la file de sortie.
        self.send
            .try_send((stamp, buffer))
            .map_err(|_| error(Loss::Closed))
    }
}

impl Iterator for Converter {
    type Item = Result<Block, Gap>;

    fn next(&mut self) -> Option<Self::Item> {
        let (stamp, bytes) = self.receive.recv().ok()?;
        let result = self.convert(stamp, &bytes);
        let _ = self.recycle.try_send(bytes);
        Some(result)
    }
}

impl Converter {
    fn convert(&mut self, stamp: Stamp, bytes: &[u8]) -> Result<Block, Gap> {
        let peak = parec::peak(bytes).ok_or(Gap {
            stamp,
            cause: Loss::Invalid,
        })?;
        for (frame, sample) in bytes.chunks_exact(4 * self.channels).zip(&mut self.mono) {
            let channel =
                |offset: usize| f32::from_le_bytes(frame[offset..offset + 4].try_into().unwrap());
            *sample = if self.channels == 1 {
                channel(0)
            } else {
                channel(0) * 0.5 + channel(4) * 0.5
            };
        }
        Ok(Block {
            stamp,
            peak,
            pcm: self.filter.apply(&self.mono),
        })
    }
}

// Filtre passe-bas à sinus cardinal fenêtré. Les mêmes phases reviennent exactement
// tous les 20 ms, y compris à 44,1 kHz. Prolongement constant aux deux bords du bloc.
const HALF: usize = 32;
struct Filter(Vec<(usize, [f32; HALF * 2])>);

impl Filter {
    fn new(rate: usize) -> Self {
        use std::f64::consts::PI;
        if rate == RATE {
            return Self(Vec::new());
        }
        let cutoff = 2.0 * 7_000.0 / rate as f64;
        Self(
            (0..FRAMES)
                .map(|i| {
                    let pos = i * rate;
                    let fraction = (pos % RATE) as f64 / RATE as f64;
                    let mut kernel: [f32; HALF * 2] = std::array::from_fn(|j| {
                        let x = (j + 1) as f64 - HALF as f64 - fraction;
                        let sinc = if x == 0.0 {
                            cutoff
                        } else {
                            (PI * cutoff * x).sin() / (PI * x)
                        };
                        (sinc * (1.0 + (PI * x / HALF as f64).cos())) as f32
                    });
                    let sum = kernel.iter().sum::<f32>();
                    for weight in &mut kernel {
                        *weight /= sum;
                    }
                    (pos / RATE, kernel)
                })
                .collect(),
        )
    }

    fn apply(&self, input: &[f32]) -> [i16; FRAMES] {
        std::array::from_fn(|i| {
            let value = if self.0.is_empty() {
                input[i]
            } else {
                let (center, weights) = &self.0[i];
                weights
                    .iter()
                    .enumerate()
                    .map(|(j, w)| {
                        let k = (center + j + 1).saturating_sub(HALF).min(input.len() - 1);
                        input[k] * w
                    })
                    .sum()
            };
            (value * 32768.0).round() as i16
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn signal(rate: usize, channels: usize, sample: impl Fn(usize, usize) -> f32) -> Vec<u8> {
        (0..rate / 50 * channels)
            .flat_map(|i| sample(i / channels, i % channels).to_le_bytes())
            .collect()
    }

    #[test]
    fn reperes_synchrones_duree_amplitude_et_derive() {
        let start = Instant::now();
        for (rate, channels) in [(44_100, 1), (48_000, 2)] {
            let (mut input, mut converter) = queue(rate, channels, 2).unwrap();
            let pulse = signal(
                rate,
                channels,
                |i, _| if i == rate / 100 { 1.0 } else { 0.0 },
            );
            let tone = signal(rate, channels, |i, ch| {
                let amp = if channels == 1 { 0.5 } else { ch as f32 };
                amp * (TAU * 1000.0 * i as f32 / rate as f32).sin()
            });
            for seq in 0..=100 {
                let jitter = if seq % 2 == 0 {
                    Duration::ZERO
                } else {
                    Duration::from_millis(3)
                };
                let received = start + PERIOD * (seq + 1) + jitter;
                let marker = seq % 50 == 0;
                input
                    .push(received, Some(if marker { &pulse } else { &tone }))
                    .unwrap();
                let block = converter.next().unwrap().unwrap();
                assert_eq!(block.stamp.start, start + PERIOD * seq);
                assert_eq!(block.stamp.sequence, u64::from(seq));
                assert_eq!(block.stamp.received, received);
                assert_eq!(block.pcm.len(), 320);
                if marker {
                    let position = (0..FRAMES).max_by_key(|i| block.pcm[*i]).unwrap();
                    assert_eq!(position, 160);
                    let area: i32 = block.pcm.iter().map(|&v| i32::from(v)).sum();
                    assert!((area - (32768 * RATE / rate) as i32).abs() < 12);
                } else {
                    for (i, &sample) in block.pcm.iter().enumerate().take(FRAMES - 16).skip(16) {
                        let reference = 16384.0 * (TAU * 1000.0 * i as f32 / RATE as f32).sin();
                        assert!((f32::from(sample) - reference).abs() < 16.0);
                    }
                }
            }
        }
    }

    #[test]
    fn filtrage_avant_decimation_et_ecretage() {
        let (mut input, mut converter) = queue(48_000, 1, 1).unwrap();
        let ultrasonic = signal(48_000, 1, |i, _| (TAU * 12000.0 * i as f32 / 48000.0).sin());
        input.push(Instant::now(), Some(&ultrasonic)).unwrap();
        let block = converter.next().unwrap().unwrap();
        assert!(block.pcm[16..304].iter().all(|v| v.unsigned_abs() < 32));
        for (v, limit) in [(-1.5, i16::MIN), (1.5, i16::MAX)] {
            input
                .push(Instant::now(), Some(&signal(48_000, 1, |_, _| v)))
                .unwrap();
            assert!(
                converter
                    .next()
                    .unwrap()
                    .unwrap()
                    .pcm
                    .iter()
                    .all(|&s| s == limit)
            );
        }
    }

    #[test]
    fn saturation_bornee_silence_trou_pilote_et_vidage_final() {
        let start = Instant::now();
        assert!(queue(48_000, 0, 5).is_none());
        assert!(queue(48_000, 2, 0).is_none());
        let (mut input, mut converter) = queue(16_000, 1, 2).unwrap();
        let silence = [0; FRAMES * 4];
        let at = |n| start + PERIOD * (n + 1);
        input.push(at(0), Some(&silence)).unwrap();
        input.push(at(1), Some(&silence)).unwrap();
        for seq in 2..6002 {
            let gap = input.push(at(seq), Some(&silence)).unwrap_err();
            assert_eq!(gap.cause, Loss::Full);
            assert_eq!(gap.stamp.start, start + PERIOD * seq);
        }
        let gap = input.push(at(6002), None).unwrap_err();
        assert_eq!(gap.cause, Loss::Driver);
        let first = converter.next().unwrap().unwrap();
        assert_eq!(first.pcm, [0; FRAMES]);
        assert_eq!(
            input.push(at(6003), Some(&[0])).unwrap_err().cause,
            Loss::Invalid
        );
        input.push(at(6004), Some(&silence)).unwrap();
        drop(input);
        assert_eq!(
            converter
                .map(|b| b.unwrap().stamp.sequence)
                .collect::<Vec<_>>(),
            [1, 6004]
        );
    }
}
