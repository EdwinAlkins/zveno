//! Tampon de forte charge entre la capture et la transcription, par piste.
//!
//! En marche normale, les blocs attendent bruts, comme avant. Quand le décodeur prend du
//! retard et que la partie brute est pleine, les blocs suivants passent dans une réserve
//! compacte, traitée ensuite dans l'ordre, petit à petit :
//!
//! - un bloc de silence (sous le seuil de parole du découpeur) ne garde que sa place dans
//!   le temps : il est rendu en zéros au décodeur ;
//! - un bloc de parole est compressé en IMA ADPCM, 4 bits par échantillon (163 octets au
//!   lieu de 640).
//!
//! Le tout reste en mémoire volatile (jamais sur disque, ADR 006), sans allocation après
//! l'ouverture. La réserve est demandée d'un bloc au système à l'ouverture, mais Linux ne
//! fournit les pages qu'à l'écriture : sans surcharge, elle ne coûte presque rien en
//! mémoire réelle. Budget relevé à la demande du porteur le 19 décembre 2026 : environ
//! 100 minutes de parole compressée par piste. Au-delà, le bloc est perdu et compté.
//! Seuls les passages en surcharge sont légèrement dégradés ; le son en marche normale ne
//! change pas.
use std::collections::VecDeque;
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex};

use super::pcm::{Block, FRAMES, PERIOD, Stamp};

/// Blocs gardés bruts : 60 s de son, comme en marche normale.
pub const HOT_BLOCKS: usize = 60 * 50;
/// Suites de blocs de même nature dans la réserve (une alternance parole-silence par suite).
const MAX_RUNS: usize = 65_536;
/// Octets d'un bloc compressé : prédicteur (2), index de pas (1), 320 échantillons sur 4 bits.
pub const PACKED: usize = 3 + FRAMES / 2;
/// Parole compressée en réserve : 48 Mio, soit environ 103 minutes de parole.
pub const RESERVE_BYTES: usize = 48 * 1024 * 1024;
/// Budget maximal d'une piste, toutes parties pleines (environ 54 Mo).
pub const TRACK_BUDGET: usize =
    HOT_BLOCKS * size_of::<Block>() + MAX_RUNS * size_of::<Run>() + RESERVE_BYTES;

// Vérifiés à la compilation : au moins 90 minutes de parole en réserve, et moins de 64 Mo
// par piste au total.
const _: () = assert!(RESERVE_BYTES / PACKED >= 90 * 60 * 50);
const _: () = assert!(TRACK_BUDGET <= 64 * 1024 * 1024);

/// Seuil de parole, identique à celui du découpeur (`speech::Stream`).
pub fn is_speech(pcm: &[i16; FRAMES]) -> bool {
    let energy: i64 = pcm.iter().map(|&s| i64::from(s).pow(2)).sum();
    energy >= FRAMES as i64 * 260 * 260
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Quiet,
    Packed,
}

/// Blocs consécutifs de même nature : séquence et début du premier, nombre.
#[derive(Clone, Copy, Debug)]
struct Run {
    kind: Kind,
    sequence: u64,
    start: std::time::Instant,
    count: u32,
}

/// Où est parti un bloc accepté.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placed {
    Raw,
    Quiet,
    Packed,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    /// Budget épuisé : le bloc est perdu.
    Full,
    /// Le lecteur est parti : la transcription s'est arrêtée.
    Closed,
}

struct Inner {
    /// Plafond de la réserve en octets (`RESERVE_BYTES`, réduit dans les essais).
    limit: usize,
    raw: VecDeque<Block>,
    runs: VecDeque<Run>,
    reserve: VecDeque<u8>,
    encoder: Adpcm,
    producer_gone: bool,
    consumer_gone: bool,
}

struct Shared {
    inner: Mutex<Inner>,
    ready: Condvar,
}

/// Côté capture : ne bloque jamais au-delà d'un verrou bref.
pub struct Producer(Arc<Shared>);
/// Côté transcription : itère dans l'ordre jusqu'à la fermeture et au vidage.
pub struct Consumer(Arc<Shared>);

/// Ouvre un tampon. Toute la mémoire est réservée ici.
pub fn backlog() -> (Producer, Consumer) {
    backlog_with(RESERVE_BYTES)
}

fn backlog_with(limit: usize) -> (Producer, Consumer) {
    let shared = Arc::new(Shared {
        inner: Mutex::new(Inner {
            limit,
            raw: VecDeque::with_capacity(HOT_BLOCKS),
            runs: VecDeque::with_capacity(MAX_RUNS),
            reserve: VecDeque::with_capacity(limit),
            encoder: Adpcm::default(),
            producer_gone: false,
            consumer_gone: false,
        }),
        ready: Condvar::new(),
    });
    (Producer(shared.clone()), Consumer(shared))
}

impl Producer {
    pub fn push(&self, block: Block) -> Result<Placed, Refused> {
        let mut inner = crate::sync::lock(&self.0.inner);
        if inner.consumer_gone {
            return Err(Refused::Closed);
        }
        let placed = inner.place(block)?;
        drop(inner);
        self.0.ready.notify_one();
        Ok(placed)
    }
}

impl Drop for Producer {
    fn drop(&mut self) {
        crate::sync::lock(&self.0.inner).producer_gone = true;
        self.0.ready.notify_all();
    }
}

impl Drop for Consumer {
    fn drop(&mut self) {
        crate::sync::lock(&self.0.inner).consumer_gone = true;
    }
}

impl Consumer {
    /// Vérifier seulement le contexte déjà reçu après la fin présumée d'une phrase.
    /// Un trou, même d'un bloc, interdit de regrouper les deux passages.
    pub(super) fn resumes(&self, mut next: u64) -> bool {
        let inner = crate::sync::lock(&self.0.inner);
        let end = next + crate::speech::LEAD_BLOCKS as u64;
        for block in &inner.raw {
            if next > end || block.stamp.sequence != next {
                return false;
            }
            if is_speech(&block.pcm) {
                return true;
            }
            next += 1;
        }
        for run in &inner.runs {
            if next > end || run.sequence != next {
                return false;
            }
            if run.kind == Kind::Packed {
                return true;
            }
            next += u64::from(run.count);
        }
        false
    }
}

impl Iterator for Consumer {
    type Item = Block;

    fn next(&mut self) -> Option<Block> {
        let mut inner = crate::sync::lock(&self.0.inner);
        loop {
            if let Some(block) = inner.take() {
                return Some(block);
            }
            if inner.producer_gone {
                return None;
            }
            inner = crate::sync::wait(&self.0.ready, inner);
        }
    }
}

impl Inner {
    fn place(&mut self, block: Block) -> Result<Placed, Refused> {
        // L'ordre est garanti : une fois la réserve entamée, tout y passe jusqu'à son vidage.
        if self.runs.is_empty() && self.raw.len() < HOT_BLOCKS {
            self.raw.push_back(block);
            return Ok(Placed::Raw);
        }
        let kind = if is_speech(&block.pcm) {
            Kind::Packed
        } else {
            Kind::Quiet
        };
        if kind == Kind::Packed && self.reserve.len() + PACKED > self.limit {
            return Err(Refused::Full);
        }
        let extends = self.runs.back().is_some_and(|run| {
            run.kind == kind && run.sequence + u64::from(run.count) == block.stamp.sequence
        });
        if !extends && self.runs.len() == MAX_RUNS {
            return Err(Refused::Full);
        }
        if kind == Kind::Packed {
            let mut packed = [0u8; PACKED];
            self.encoder.encode(&block.pcm, &mut packed);
            self.reserve.extend(packed);
        }
        match self.runs.back_mut() {
            Some(run) if extends => run.count += 1,
            _ => self.runs.push_back(Run {
                kind,
                sequence: block.stamp.sequence,
                start: block.stamp.start,
                count: 1,
            }),
        }
        Ok(match kind {
            Kind::Packed => Placed::Packed,
            Kind::Quiet => Placed::Quiet,
        })
    }

    fn take(&mut self) -> Option<Block> {
        if let Some(block) = self.raw.pop_front() {
            return Some(block);
        }
        let run = self.runs.front_mut()?;
        let stamp = Stamp {
            sequence: run.sequence,
            start: run.start,
            received: run.start + PERIOD,
        };
        let kind = run.kind;
        run.sequence += 1;
        run.start += PERIOD;
        run.count -= 1;
        if run.count == 0 {
            self.runs.pop_front();
        }
        let mut pcm = [0i16; FRAMES];
        if kind == Kind::Packed {
            let mut packed = [0u8; PACKED];
            for (byte, value) in packed.iter_mut().zip(self.reserve.drain(..PACKED)) {
                *byte = value;
            }
            Adpcm::decode(&packed, &mut pcm);
        }
        let peak = pcm.iter().map(|&s| s.unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0;
        Some(Block { stamp, pcm, peak })
    }
}

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const INDEX: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// Codec IMA ADPCM. L'état de l'encodeur continue d'un bloc au suivant pour la qualité ;
/// chaque bloc porte l'état de départ et se décode seul.
#[derive(Default, Clone, Copy)]
struct Adpcm {
    predictor: i32,
    index: i32,
}

impl Adpcm {
    fn step(&mut self, code: u8) -> i16 {
        let step = STEPS[self.index as usize];
        let mut diff = step >> 3;
        if code & 4 != 0 {
            diff += step;
        }
        if code & 2 != 0 {
            diff += step >> 1;
        }
        if code & 1 != 0 {
            diff += step >> 2;
        }
        self.predictor = if code & 8 != 0 {
            self.predictor - diff
        } else {
            self.predictor + diff
        }
        .clamp(-32768, 32767);
        self.index = (self.index + INDEX[usize::from(code & 7)]).clamp(0, 88);
        self.predictor as i16
    }

    fn encode(&mut self, pcm: &[i16; FRAMES], out: &mut [u8; PACKED]) {
        out[..2].copy_from_slice(&(self.predictor as i16).to_le_bytes());
        out[2] = self.index as u8;
        for (i, &sample) in pcm.iter().enumerate() {
            let step = STEPS[self.index as usize];
            let mut diff = i32::from(sample) - self.predictor;
            let mut code = 0u8;
            if diff < 0 {
                code = 8;
                diff = -diff;
            }
            if diff >= step {
                code |= 4;
                diff -= step;
            }
            if diff >= step >> 1 {
                code |= 2;
                diff -= step >> 1;
            }
            if diff >= step >> 2 {
                code |= 1;
            }
            self.step(code);
            out[3 + i / 2] |= if i % 2 == 0 { code } else { code << 4 };
        }
    }

    fn decode(packed: &[u8; PACKED], pcm: &mut [i16; FRAMES]) {
        let mut state = Adpcm {
            predictor: i32::from(i16::from_le_bytes([packed[0], packed[1]])),
            index: i32::from(packed[2]).min(88),
        };
        for (i, sample) in pcm.iter_mut().enumerate() {
            let byte = packed[3 + i / 2];
            let code = if i % 2 == 0 { byte & 15 } else { byte >> 4 };
            *sample = state.step(code);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn block(origin: Instant, sequence: u64, voice: bool) -> Block {
        let mut pcm = [0i16; FRAMES];
        if voice {
            for (i, s) in pcm.iter_mut().enumerate() {
                let t = (sequence as usize * FRAMES + i) as f32 / 16_000.0;
                *s = ((t * 440.0 * std::f32::consts::TAU).sin() * 8000.0
                    + (t * 1250.0 * std::f32::consts::TAU).sin() * 3000.0)
                    as i16;
            }
        }
        Block {
            stamp: Stamp {
                sequence,
                start: origin + PERIOD * sequence as u32,
                received: origin + PERIOD * (sequence as u32 + 1),
            },
            pcm,
            peak: 0.0,
        }
    }

    #[test]
    fn compression_fidele_a_la_parole() {
        let origin = Instant::now();
        let mut encoder = Adpcm::default();
        let (mut signal, mut noise) = (0f64, 0f64);
        for seq in 0..50 {
            let b = block(origin, seq, true);
            let mut packed = [0u8; PACKED];
            encoder.encode(&b.pcm, &mut packed);
            let mut back = [0i16; FRAMES];
            Adpcm::decode(&packed, &mut back);
            for (a, z) in b.pcm.iter().zip(back) {
                signal += f64::from(*a).powi(2);
                noise += (f64::from(*a) - f64::from(z)).powi(2);
            }
        }
        let snr = 10.0 * (signal / noise).log10();
        assert!(snr > 20.0, "rapport signal/bruit {snr:.1} dB");
    }

    #[test]
    fn surcharge_gardee_dans_l_ordre_puis_rendue_petit_a_petit() {
        let origin = Instant::now();
        let (send, receive) = backlog();
        let total = HOT_BLOCKS as u64 + 3000;
        let mut placed = Vec::new();
        for seq in 0..total {
            // Au-delà de la partie brute : alternance de 1 s de parole et 1 s de silence.
            let voice = seq < HOT_BLOCKS as u64 || (seq / 50) % 2 == 0;
            placed.push(send.push(block(origin, seq, voice)).unwrap());
        }
        assert!(placed[..HOT_BLOCKS].iter().all(|p| *p == Placed::Raw));
        assert!(placed[HOT_BLOCKS..].contains(&Placed::Quiet));
        assert!(placed[HOT_BLOCKS..].contains(&Placed::Packed));
        drop(send);
        let out: Vec<Block> = receive.collect();
        assert_eq!(out.len() as u64, total);
        for (i, b) in out.iter().enumerate() {
            assert_eq!(b.stamp.sequence, i as u64);
            assert_eq!(b.stamp.start, origin + PERIOD * i as u32);
        }
        // Silence rendu en zéros, parole reconnue comme parole par le découpeur.
        let quiet = &out[HOT_BLOCKS + 50];
        assert!(quiet.pcm.iter().all(|&s| s == 0));
        assert!(is_speech(&out[HOT_BLOCKS + 10].pcm));
    }

    #[test]
    fn budget_epuise_perte_comptee_puis_reprise() {
        let origin = Instant::now();
        let limit = 1000 * PACKED;
        let (send, receive) = backlog_with(limit);
        let capacity = HOT_BLOCKS + limit / PACKED;
        for seq in 0..capacity as u64 {
            send.push(block(origin, seq, true)).unwrap();
        }
        assert_eq!(
            send.push(block(origin, capacity as u64, true)),
            Err(Refused::Full)
        );
        // Le silence ne coûte presque rien : il passe encore.
        assert_eq!(
            send.push(block(origin, capacity as u64 + 1, false)),
            Ok(Placed::Quiet)
        );
        drop(receive);
        assert_eq!(
            send.push(block(origin, capacity as u64 + 2, true)),
            Err(Refused::Closed)
        );
    }

    #[test]
    fn lecteur_reveille_par_chaque_bloc_et_par_la_fermeture() {
        let origin = Instant::now();
        let (send, receive) = backlog();
        let reader = std::thread::spawn(move || receive.count());
        for seq in 0..10 {
            send.push(block(origin, seq, true)).unwrap();
        }
        drop(send);
        assert_eq!(reader.join().unwrap(), 10);
    }

    /// Mémoire résidente du processus, en octets (Linux).
    fn resident() -> usize {
        let statm = std::fs::read_to_string("/proc/self/statm").unwrap();
        let pages: usize = statm.split_whitespace().nth(1).unwrap().parse().unwrap();
        pages * 4096
    }

    /// Mesure : `cargo test --release -p zveno --lib reserve_non_utilisee -- --ignored`.
    #[test]
    #[ignore = "mesure de la mémoire résidente, à lancer seule"]
    fn reserve_non_utilisee_presque_gratuite() {
        let before = resident();
        let tampons: Vec<_> = (0..2).map(|_| backlog()).collect();
        let opened = resident();
        let origin = Instant::now();
        // Une minute brute puis dix minutes de parole en réserve, sur une piste.
        for seq in 0..(HOT_BLOCKS + 10 * 60 * 50) as u64 {
            tampons[0].0.push(block(origin, seq, true)).unwrap();
        }
        let filled = resident();
        eprintln!(
            "ouverture des deux pistes : {:.1} Mo ; après 1 min brute + 10 min compressées : {:.1} Mo",
            (opened - before) as f64 / 1e6,
            (filled - before) as f64 / 1e6
        );
        assert!(opened - before < 8_000_000);
    }
}
