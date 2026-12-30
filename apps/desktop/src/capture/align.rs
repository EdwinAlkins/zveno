//! Retard entre le son joué par l'ordinateur et son écho dans le micro.
//!
//! Les deux flux démarrent séparément, arrivent par paquets irréguliers et peuvent suivre deux
//! horloges différentes (micro USB, enceinte Bluetooth). Le retard est donc mesuré pendant toute
//! la capture, dans les deux sens, à partir du son lui-même.
use sonora_fft::fft4g::Fft4g;

use super::pcm::{FRAMES, RATE};

const MS: usize = RATE / 1000;
/// Durée de micro comparée à chaque mesure.
const COMPARED: usize = 2 * RATE;
/// Écarts cherchés autour de la dernière livraison des deux flux.
const EARLY: usize = 500 * MS;
const LATE: usize = 700 * MS;
const SEARCHED: usize = COMPARED + EARLY + LATE;
const FOURIER: usize = 65_536;
/// Une mesure toutes les 500 ms.
const EVERY: usize = RATE / 2;
/// Bande utile de la voix, en raies de la transformée.
const BAND: std::ops::Range<usize> = 200 * FOURIER / RATE..4_000 * FOURIER / RATE;
/// Hauteur du pic, en multiples du niveau moyen de la corrélation : deux mesures proches de
/// suite au-dessus du premier seuil, ou une seule au-dessus du second.
const LIKELY: f32 = 8.;
const CERTAIN: f32 = 16.;
/// Deux mesures « proches ».
const NEAR: i64 = 5 * MS as i64;
/// Moins de -60 dB en moyenne : du silence, rien à comparer.
const SILENCE: f32 = 1e-6;

/// Dernières secondes d'un flux, rangées par position. Un trou y devient du silence.
pub(super) struct History {
    samples: Box<[i16]>,
    end: i64,
}

impl History {
    pub fn new(seconds: usize) -> Self {
        Self {
            samples: vec![0; seconds * RATE].into(),
            end: 0,
        }
    }

    pub fn end(&self) -> i64 {
        self.end
    }

    pub fn write(&mut self, at: i64, block: &[i16; FRAMES]) {
        let size = self.samples.len() as i64;
        for hole in self.end.max(at - size)..at {
            self.samples[hole.rem_euclid(size) as usize] = 0;
        }
        for (i, s) in (at..).zip(block) {
            self.samples[i.rem_euclid(size) as usize] = *s;
        }
        self.end = self.end.max(at + FRAMES as i64);
    }

    fn get(&self, at: i64) -> i16 {
        let size = self.samples.len() as i64;
        let known = (self.end - size..self.end).contains(&at);
        if known {
            self.samples[at.rem_euclid(size) as usize]
        } else {
            0
        }
    }

    pub fn block(&self, from: i64) -> [i16; FRAMES] {
        std::array::from_fn(|i| self.get(from + i as i64))
    }

    fn copy(&self, from: i64, out: &mut [f32]) {
        for (at, o) in (from..).zip(out) {
            *o = f32::from(self.get(at)) / 32_768.;
        }
    }
}

/// Ce qu'une mesure a donné, pour le journal.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Counts {
    /// Mesures avec du son sur les deux pistes.
    pub tried: u64,
    pub sure: u64,
    /// Dernière hauteur de pic.
    pub height: f32,
}

pub(super) struct Aligner {
    fourier: Fft4g,
    mic: Vec<f32>,
    played: Vec<f32>,
    since: usize,
    candidate: Option<i64>,
    pub counts: Counts,
}

impl Aligner {
    pub fn new() -> Self {
        Self {
            fourier: Fft4g::new(FOURIER),
            mic: vec![0.; FOURIER],
            played: vec![0.; FOURIER],
            since: 0,
            candidate: None,
            counts: Counts::default(),
        }
    }

    /// À appeler à chaque bloc du micro. Retard de l'écho en échantillons, quand il est sûr :
    /// le micro à la position `p` reprend le son joué à la position `p - retard`.
    pub fn measure(
        &mut self,
        mic: &History,
        played: impl FnOnce(&mut dyn FnMut(&History)),
    ) -> Option<i64> {
        self.since += FRAMES;
        if self.since < EVERY {
            return None;
        }
        self.since = 0;
        // Le micro s'arrête assez tôt pour que tout le son joué correspondant soit arrivé.
        let start = mic.end() - (EARLY + COMPARED) as i64;
        let mut from = 0;
        self.mic.fill(0.);
        self.played.fill(0.);
        mic.copy(start, &mut self.mic[..COMPARED]);
        let buffer = &mut self.played;
        played(&mut |history| {
            from = history.end() - SEARCHED as i64;
            history.copy(from, &mut buffer[..SEARCHED]);
        });
        let loud = |x: &[f32]| x.iter().map(|v| v * v).sum::<f32>() > x.len() as f32 * SILENCE;
        if !loud(&self.mic[..COMPARED]) || !loud(&self.played[..SEARCHED]) {
            return None;
        }
        self.counts.tried += 1;
        let (shift, height) = self.peak();
        self.counts.height = height;
        let delay = start - from - shift as i64;
        let close = |c: i64| (c - delay).abs() <= NEAR;
        let sure = height >= CERTAIN || (height >= LIKELY && self.candidate.is_some_and(close));
        self.candidate = (height >= LIKELY).then_some(delay);
        self.counts.sure += u64::from(sure);
        sure.then_some(delay)
    }

    /// Corrélation où chaque fréquence compte presque autant : le pic reste net malgré la
    /// réverbération de la pièce et la hauteur régulière d'une voix.
    fn peak(&mut self) -> (usize, f32) {
        self.fourier.rdft(&mut self.mic);
        self.fourier.rdft(&mut self.played);
        let bins = self.played.as_chunks_mut::<2>().0.iter_mut();
        for (k, (x, m)) in bins.zip(self.mic.as_chunks::<2>().0).enumerate() {
            let ([a, b], [c, d]) = (*x, *m);
            *x = if BAND.contains(&k) {
                let (re, im) = (a * c + b * d, b * c - a * d);
                let weight = (re * re + im * im + f32::MIN_POSITIVE).powf(-0.4);
                [re * weight, im * weight]
            } else {
                [0.; 2]
            };
        }
        self.fourier.irdft(&mut self.played);
        let range = &self.played[..=EARLY + LATE];
        let mean = (range.iter().map(|v| v * v).sum::<f32>() / range.len() as f32).sqrt();
        let best = (0..range.len()).max_by(|a, b| range[*a].abs().total_cmp(&range[*b].abs()));
        let best = best.unwrap_or(0);
        (best, range[best].abs() / mean.max(f32::MIN_POSITIVE))
    }
}
