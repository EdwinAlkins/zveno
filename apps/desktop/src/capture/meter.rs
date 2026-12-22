//! Test volontaire d'un seul périphérique. Le lecteur ne publie qu'une crête,
//! sans file de son, transcription ni accès au stockage.
use super::{
    graph, parec,
    session::Session,
    sources::{self, Kind, Source},
};
use carnet_core::t;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Default, Clone, Copy)]
pub(crate) struct Reading {
    pub connected: bool,
    pub playing: bool,
    pub tone_error: Option<&'static str>,
    last: Option<(Instant, f32)>,
}

impl Reading {
    fn observe(&mut self, now: Instant, amplitude: f32) {
        if self.connected {
            let peak = 20.0 * amplitude.log10();
            // Attaque immédiate. La crête retombe de 36 dB par seconde.
            let db = self.db(now).map_or(peak, |previous| previous.max(peak));
            self.last = Some((
                now,
                if amplitude == 0. && db < -60. {
                    f32::NEG_INFINITY
                } else {
                    db
                },
            ));
        }
    }

    pub fn db(&self, now: Instant) -> Option<f32> {
        let (at, db) = self.last?;
        let age = now.saturating_duration_since(at);
        (age < Duration::from_secs(1)).then_some(db - age.as_secs_f32() * 36.0)
    }
}

pub(crate) struct Meter {
    pub source: Source,
    reading: Arc<Mutex<Reading>>,
    tone: Option<mpsc::SyncSender<()>>,
    worker: thread::JoinHandle<Result<(), &'static str>>,
}

impl Meter {
    pub fn start(source: Source) -> Self {
        let reading = Arc::new(Mutex::new(Reading::default()));
        let target = source.clone();
        let levels = reading.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || run(&target, &levels, rx));
        Self {
            source,
            reading,
            tone: Some(tx),
            worker,
        }
    }

    pub fn reading(&self) -> Reading {
        *crate::sync::lock(&self.reading)
    }

    pub fn play(&self) {
        if let Some(tx) = &self.tone {
            let _ = tx.try_send(());
        }
    }

    pub fn stop(&mut self) {
        self.tone = None;
    }

    pub fn stopping(&self) -> bool {
        self.tone.is_none()
    }

    pub fn finished(&self) -> bool {
        self.worker.is_finished()
    }

    pub fn join(self) -> Result<(), &'static str> {
        drop(self.tone);
        self.worker
            .join()
            .unwrap_or(Err(t!("Test audio interrompu.", "Audio test interrupted.")))
    }
}

fn run(
    source: &Source,
    reading: &Mutex<Reading>,
    commands: mpsc::Receiver<()>,
) -> Result<(), &'static str> {
    let session = Session::watch()?;
    let inventory = sources::probe()
        .map_err(|_| t!("Serveur audio indisponible.", "Audio server unavailable."))?;
    if let Some(error) = graph::fault(source, &inventory) {
        return Err(error);
    }
    session.check()?;
    if matches!(commands.try_recv(), Err(mpsc::TryRecvError::Disconnected)) {
        return Ok(());
    }
    let channels = if source.kind == Kind::Microphone {
        1
    } else {
        2
    };
    let (stream, pcm, log) = parec::Stream::open(&source.name, channels).map_err(|_| {
        t!(
            "Impossible d’ouvrir ce périphérique avec parec.",
            "Could not open this device with parec."
        )
    })?;
    thread::scope(|scope| {
        let (events, rx) = mpsc::sync_channel(4);
        let audio = events.clone();
        scope.spawn(move || {
            parec::read_blocks(pcm, channels, |block| {
                let Some(peak) = parec::peak(block) else {
                    return false;
                };
                crate::sync::lock(reading).observe(Instant::now(), peak);
                true
            });
            let _ = audio.send(Err(t!("Signal interrompu.", "Signal interrupted.")));
        });
        scope.spawn(move || {
            for line in BufReader::new(log).lines().map_while(Result::ok) {
                if let Some(event) = parec::diagnostic(&line, &source.name, source.index)
                    && (events.send(event).is_err() || event.is_err())
                {
                    return;
                }
            }
            let _ = events.send(Err(t!(
                "Connexion audio interrompue.",
                "Audio connection interrupted."
            )));
        });
        let result = (|| {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut watch = graph::Watch::new();
            let mut tone: Option<Tone> = None;
            loop {
                session.check()?;
                if let Some(inventory) = watch.inventory()
                    && let Some(problem) = graph::fault(source, &inventory?)
                {
                    return Err(problem);
                }
                match commands.try_recv() {
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                    Ok(()) if tone.is_none() && crate::sync::lock(reading).connected => {
                        let result = Tone::play(source);
                        let mut level = crate::sync::lock(reading);
                        level.tone_error = result.as_ref().err().copied();
                        tone = result.ok();
                        level.playing = tone.is_some();
                    }
                    _ => {}
                }
                if let Some(player) = &mut tone
                    && let Some(result) = player.finished()
                {
                    tone = None;
                    let mut level = crate::sync::lock(reading);
                    level.playing = false;
                    level.tone_error = result.err();
                }
                match rx.recv_timeout(Duration::from_millis(20)) {
                    Ok(event) => {
                        event?;
                        crate::sync::lock(reading).connected = true;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(t!("Test interrompu.", "Test interrupted."));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                if Instant::now() > deadline && !crate::sync::lock(reading).connected {
                    return Err(t!(
                        "La source demandée n’a pas été confirmée.",
                        "The requested source was not confirmed."
                    ));
                }
            }
        })();
        // Fermer les tubes avant de rejoindre les lecteurs, même en silence.
        drop(rx);
        drop(stream);
        result
    })
}

struct Tone(Child, Instant);

impl Tone {
    fn play(source: &Source) -> Result<Self, &'static str> {
        let Kind::Monitor { sink } = &source.kind else {
            return Err(t!("Sortie requise.", "Output required."));
        };
        if sink.trim().is_empty() || sink.starts_with('@') {
            return Err(t!("Sortie non identifiée.", "Output not identified."));
        }
        let mut child = Command::new("pacat")
            .args([
                "--playback",
                "--raw",
                "--format=s16le",
                "--rate=48000",
                "--channels=1",
                "--latency-msec=50",
            ])
            .arg(format!("--device={sink}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                t!(
                    "Lecture impossible. Vérifiez la présence de pacat.",
                    "Could not play. Check that pacat is installed."
                )
            })?;
        let mut input = child.stdin.take().unwrap();
        thread::spawn(move || {
            let _ = input.write_all(&chime());
        });
        Ok(Self(child, Instant::now()))
    }

    fn finished(&mut self) -> Option<Result<(), &'static str>> {
        match self.0.try_wait() {
            Ok(None) if self.1.elapsed() < Duration::from_secs(4) => None,
            Ok(Some(status)) if status.success() => Some(Ok(())),
            _ => Some(Err(t!(
                "Le son de test n’a pas pu être lu sur cette sortie.",
                "The test sound could not be played on this output."
            ))),
        }
    }
}

impl Drop for Tone {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// Deux notes brèves à faible amplitude, sans toucher au volume du système.
fn chime() -> Vec<u8> {
    use std::f32::consts::TAU;
    (0..36_000)
        .flat_map(|i| {
            let freq = if i < 18_000 { 523.25 } else { 659.25 };
            let t = (i % 18_000) as f32 / 48_000.0;
            let envelope = (t * 80.0).min(1.0) * (1.0 - t / 0.375).powi(2);
            ((3200.0 * envelope * (TAU * freq * t).sin()) as i16).to_le_bytes()
        })
        .collect()
}

#[cfg(test)]
impl Meter {
    pub(crate) fn simulated(source: Source) -> Self {
        let (tx, rx) = mpsc::sync_channel(1);
        let mut reading = Reading {
            connected: true,
            ..Default::default()
        };
        reading.observe(Instant::now(), 0.24);
        Self {
            source,
            reading: Arc::new(Mutex::new(reading)),
            tone: Some(tx),
            worker: thread::spawn(move || {
                while rx.recv().is_ok() {}
                Ok(())
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jauge_confirmee_cretes_silence_et_absence_de_blocs() {
        let now = Instant::now();
        let mut r = Reading::default();
        r.observe(now, 1.0);
        assert!(r.db(now).is_none());
        r.connected = true;
        r.observe(now, 0.0);
        assert_eq!(r.db(now), Some(f32::NEG_INFINITY));
        r.observe(now, 0.5);
        assert!((r.db(now).unwrap() + 6.02).abs() < 0.01);
        let later = now + Duration::from_millis(250);
        r.observe(later, 0.0);
        assert!((r.db(later).unwrap() + 15.02).abs() < 0.01);
        assert!(r.db(later + Duration::from_secs(1)).is_none());
        for i in 1..=100 {
            r.observe(later + Duration::from_millis(i * 20), 0.);
        }
        assert_eq!(
            r.db(later + Duration::from_secs(2)),
            Some(f32::NEG_INFINITY)
        );
    }
    #[test]
    fn son_de_test_borne_et_sans_clic_aux_extremites() {
        let bytes = chime();
        let samples = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes(*b).unsigned_abs())
            .collect::<Vec<_>>();
        assert_eq!(samples.len(), 36_000);
        for note in samples.chunks(18_000) {
            assert_eq!((note[0], note[17_999]), (0, 0));
            assert!((2800..=3200).contains(note.iter().max().unwrap()));
        }
    }
}
