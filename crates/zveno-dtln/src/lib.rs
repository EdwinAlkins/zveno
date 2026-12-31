//! Petit modèle d'annulation d'écho DTLN-aec (128 unités), à 16 kHz mono.
//!
//! Modèle et poids de Nils L. Westhausen, <https://github.com/breizhn/DTLN-aec>, licence MIT
//! (fichier `LICENSE`). Le calcul est réécrit ici : deux réseaux à deux couches LSTM ne
//! justifient pas de livrer un moteur ONNX. Les poids sont ceux du modèle publié, en f16.
use sonora_fft::fft4g::Fft4g;

const WEIGHTS: &[u8] = include_bytes!("dtln_128.f16");
const RATE: usize = 16_000;
const WINDOW: usize = 512;
const HOP: usize = 128;
const BINS: usize = WINDOW / 2 + 1;
const UNITS: usize = 128;
const EPSILON: f32 = 1e-7;

struct Weights(std::slice::Iter<'static, [u8; 2]>);

impl Weights {
    fn take(&mut self, count: usize) -> Vec<f32> {
        let read = self.0.by_ref().take(count);
        read.map(|b| f16(u16::from_le_bytes(*b))).collect()
    }
}

fn f16(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1. } else { -1. };
    let fraction = f32::from(bits & 0x3ff) / 1024.;
    match i32::from(bits >> 10 & 0x1f) {
        0 => sign * fraction * 2f32.powi(-14),
        e => sign * (1. + fraction) * 2f32.powi(e - 15),
    }
}

/// Matrice rangée par entrée : `sortie += entrée × poids`.
struct Matrix(Vec<f32>);

impl Matrix {
    fn add(&self, input: &[f32], output: &mut [f32]) {
        for (x, row) in input.iter().zip(self.0.chunks_exact(output.len())) {
            for (y, w) in output.iter_mut().zip(row) {
                *y += x * w;
            }
        }
    }
}

struct Norm {
    scale: Vec<f32>,
    shift: Vec<f32>,
}

impl Norm {
    fn apply(&self, x: &mut [f32]) {
        let count = x.len() as f32;
        let mean = x.iter().sum::<f32>() / count;
        let variance = x.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / count;
        let gain = 1. / (variance + EPSILON).sqrt();
        for ((v, a), b) in x.iter_mut().zip(&self.scale).zip(&self.shift) {
            *v = (*v - mean) * gain * a + b;
        }
    }
}

struct Lstm {
    input: Matrix,
    recurrent: Matrix,
    bias: Vec<f32>,
    hidden: [f32; UNITS],
    cell: [f32; UNITS],
}

impl Lstm {
    fn step(&mut self, input: &[f32]) {
        let mut gates = [0.; 4 * UNITS];
        gates.copy_from_slice(&self.bias);
        self.input.add(input, &mut gates);
        self.recurrent.add(&self.hidden, &mut gates);
        for u in 0..UNITS {
            let [enter, forget, new, leave] = [0, 1, 2, 3].map(|g| gates[g * UNITS + u]);
            self.cell[u] = sigmoid(forget) * self.cell[u] + sigmoid(enter) * new.tanh();
            self.hidden[u] = sigmoid(leave) * self.cell[u].tanh();
        }
    }
}

fn sigmoid(x: f32) -> f32 {
    1. / (1. + (-x).exp())
}

/// Un des deux réseaux : micro et référence normalisés, deux LSTM, puis un masque.
struct Network {
    norms: [Norm; 2],
    layers: [Lstm; 2],
    mask: Matrix,
    bias: Vec<f32>,
}

impl Network {
    fn load(weights: &mut Weights, width: usize) -> Self {
        let mut norm = || Norm {
            scale: weights.take(width),
            shift: weights.take(width),
        };
        let norms = [norm(), norm()];
        let mut layer = |inputs: usize| Lstm {
            input: Matrix(weights.take(inputs * 4 * UNITS)),
            recurrent: Matrix(weights.take(UNITS * 4 * UNITS)),
            bias: weights.take(4 * UNITS),
            hidden: [0.; UNITS],
            cell: [0.; UNITS],
        };
        Self {
            norms,
            layers: [layer(2 * width), layer(UNITS)],
            mask: Matrix(weights.take(UNITS * width)),
            bias: weights.take(width),
        }
    }

    fn mask(&mut self, mic: &mut [f32], played: &mut [f32], mask: &mut [f32]) {
        self.norms[0].apply(mic);
        self.norms[1].apply(played);
        let mut both = [0.; 2 * WINDOW];
        let both = &mut both[..2 * mic.len()];
        both[..mic.len()].copy_from_slice(mic);
        both[mic.len()..].copy_from_slice(played);
        let [first, second] = &mut self.layers;
        first.step(both);
        second.step(&first.hidden);
        mask.copy_from_slice(&self.bias);
        self.mask.add(&second.hidden, mask);
        mask.iter_mut().for_each(|v| *v = sigmoid(*v));
    }
}

/// Le réseau seul : la référence doit déjà être alignée.
struct Model {
    fourier: Fft4g,
    spectral: Network,
    encoder: Matrix,
    temporal: Network,
    decoder: Matrix,
    mic: [f32; WINDOW],
    played: [f32; WINDOW],
    sum: [f32; WINDOW],
}

impl Model {
    fn new() -> Self {
        let mut weights = Weights(WEIGHTS.as_chunks().0.iter());
        Self {
            fourier: Fft4g::new(WINDOW),
            spectral: Network::load(&mut weights, BINS),
            encoder: Matrix(weights.take(WINDOW * WINDOW)),
            temporal: Network::load(&mut weights, WINDOW),
            decoder: Matrix(weights.take(WINDOW * WINDOW)),
            mic: [0.; WINDOW],
            played: [0.; WINDOW],
            sum: [0.; WINDOW],
        }
    }

    fn forget(&mut self) {
        for network in [&mut self.spectral, &mut self.temporal] {
            for layer in &mut network.layers {
                layer.hidden.fill(0.);
                layer.cell.fill(0.);
            }
        }
    }

    /// Un pas de 8 ms. La sortie correspond au micro d'il y a `WINDOW - HOP` échantillons.
    fn step(&mut self, mic: &[f32], played: &[f32], out: &mut Vec<f32>) {
        for (window, new) in [(&mut self.mic, mic), (&mut self.played, played)] {
            window.copy_within(HOP.., 0);
            window[WINDOW - HOP..].copy_from_slice(new);
        }
        let mut spectrum = self.mic;
        self.fourier.rdft(&mut spectrum);
        let mut reference = self.played;
        self.fourier.rdft(&mut reference);
        let mut mask = [0.; BINS];
        let (mut a, mut b) = (levels(&spectrum), levels(&reference));
        self.spectral.mask(&mut a, &mut b, &mut mask);
        spectrum[0] *= mask[0];
        spectrum[1] *= mask[BINS - 1];
        for (pair, m) in spectrum[2..]
            .as_chunks_mut::<2>()
            .0
            .iter_mut()
            .zip(&mask[1..])
        {
            *pair = pair.map(|v| v * m);
        }
        self.fourier.irdft(&mut spectrum);
        spectrum.iter_mut().for_each(|v| *v *= 2. / WINDOW as f32);

        let mut coded = [0.; WINDOW];
        self.encoder.add(&spectrum, &mut coded);
        let mut reference = [0.; WINDOW];
        self.encoder.add(&self.played, &mut reference);
        let mut mask = [0.; WINDOW];
        let mut normal = coded;
        self.temporal.mask(&mut normal, &mut reference, &mut mask);
        coded.iter_mut().zip(&mask).for_each(|(v, m)| *v *= m);
        self.sum.copy_within(HOP.., 0);
        self.sum[WINDOW - HOP..].fill(0.);
        self.decoder.add(&coded, &mut self.sum);
        out.extend_from_slice(&self.sum[..HOP]);
    }
}

/// Énergies en échelle logarithmique. La transformée range la dernière bande en deuxième place.
fn levels(spectrum: &[f32; WINDOW]) -> [f32; BINS] {
    std::array::from_fn(|k| {
        let power = match k {
            0 => spectrum[0].powi(2),
            _ if k == BINS - 1 => spectrum[1].powi(2),
            _ => spectrum[2 * k].powi(2) + spectrum[2 * k + 1].powi(2),
        };
        (power + EPSILON).ln()
    })
}

/// Annuleur en continu. Rend autant d'échantillons qu'il en reçoit, 32 ms plus tard. L'appelant
/// aligne le son joué sur son écho : le modèle ne rattrape lui-même qu'un petit écart.
pub struct Canceller {
    model: Model,
    mic: Vec<f32>,
    played: Vec<f32>,
    out: Vec<f32>,
}

impl Default for Canceller {
    fn default() -> Self {
        Self {
            model: Model::new(),
            mic: Vec::new(),
            played: Vec::new(),
            out: vec![0.; HOP],
        }
    }
}

impl Canceller {
    /// Avance du son joué sur son écho attendue par le modèle, en échantillons.
    pub const AHEAD: usize = RATE / 100;

    /// Un grand changement d'alignement a trompé le modèle : sans remise à zéro, il mettrait
    /// plusieurs secondes à l'oublier.
    pub fn forget(&mut self) {
        self.model.forget();
    }

    /// `mic`, `played` et `out` ont la même longueur.
    pub fn process(&mut self, mic: &[i16], played: &[i16], out: &mut [i16]) {
        assert!(mic.len() == played.len() && mic.len() == out.len());
        for (waiting, new) in [(&mut self.mic, mic), (&mut self.played, played)] {
            waiting.extend(new.iter().map(|s| f32::from(*s) / 32_768.));
        }
        let ready = self.mic.len() / HOP * HOP;
        let steps = self.mic.as_chunks::<HOP>().0;
        for (mic, played) in steps.iter().zip(self.played.as_chunks::<HOP>().0) {
            self.model.step(mic, played, &mut self.out);
        }
        self.mic.drain(..ready);
        self.played.drain(..ready);
        for (o, v) in out.iter_mut().zip(self.out.drain(..mic.len())) {
            *o = (v * 32_767.).clamp(-32_768., 32_767.) as i16;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poids_tous_lus_et_demi_precision_exacte() {
        assert_eq!(WEIGHTS.len(), 2 * 1_809_285);
        let mut weights = Weights(WEIGHTS.as_chunks().0.iter());
        Network::load(&mut weights, BINS);
        weights.take(WINDOW * WINDOW);
        Network::load(&mut weights, WINDOW);
        assert_eq!(weights.take(WINDOW * WINDOW + 1).len(), WINDOW * WINDOW);
        assert_eq!([0x3c00, 0xc000, 0x3555, 0x0001].map(f16)[..2], [1., -2.]);
        assert!((f16(0x3555) - 0.333_25).abs() < 1e-5 && f16(1) == 2f32.powi(-24));
    }

    #[test]
    fn autant_d_echantillons_rendus_que_recus() {
        let mut canceller = Canceller::default();
        for size in [320, 1, 127, 640] {
            let (sound, mut out) = (vec![500; size], vec![i16::MAX; size]);
            canceller.process(&sound, &sound, &mut out);
            assert!(out.iter().all(|s| *s != i16::MAX));
            assert!(canceller.mic.len() < HOP);
        }
    }
}
