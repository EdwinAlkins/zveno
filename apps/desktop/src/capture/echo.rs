//! Sans casque, le micro reprend les participants. Retirer leur voix avant la transcription,
//! avec le son que l'ordinateur joue comme référence. `zveno_core::echo` compare ensuite les
//! textes et masque ce qui passe encore.
//!
//! Le traitement vit sur le fil de conversion du micro, jamais sur celui du pilote. Au moindre
//! échec, le son brut continue : mieux vaut un doublon qu'une parole perdue.
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};

use super::backlog::is_speech;
use super::pcm::{Block, FRAMES, PERIOD, RATE};

/// Le micro attend ici que la référence du même instant soit arrivée (500 ms).
const HOLD: usize = 25;
/// La référence est avancée : les deux flux n'ont pas la même latence, et un écho qui
/// précéderait son origine ne pourrait pas être retiré.
const LEAD: Duration = Duration::from_millis(80);
/// Référence gardée si le micro ne livre plus rien (2 s).
const KEPT: usize = 100;
/// Sonora travaille par trames de 10 ms.
const FRAME: usize = RATE / 100;

/// Les deux méthodes à l'essai, au choix dans les Réglages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    /// AEC3 de WebRTC : très léger.
    #[default]
    Sonora,
    /// Petit modèle : garde mieux la voix quand deux personnes parlent ensemble.
    Dtln,
}

impl Method {
    pub const ALL: [Self; 2] = [Self::Sonora, Self::Dtln];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Sonora => "sonora",
            Self::Dtln => "dtln",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }
}

enum Engine {
    Sonora(Box<AudioProcessing>),
    Dtln(Box<zveno_dtln::Canceller>),
}

impl Engine {
    fn new(method: Method) -> Self {
        match method {
            Method::Sonora => {
                let format = StreamConfig::new(RATE as u32, 1);
                let config = Config {
                    echo_canceller: Some(EchoCanceller::default()),
                    ..Default::default()
                };
                let engine = AudioProcessing::builder()
                    .config(config)
                    .capture_config(format)
                    .render_config(format)
                    .build();
                Self::Sonora(Box::new(engine))
            }
            Method::Dtln => {
                let delay = LEAD.as_millis() as usize * RATE / 1000;
                Self::Dtln(Box::new(zveno_dtln::Canceller::new(delay)))
            }
        }
    }

    fn clean(&mut self, raw: &[i16; FRAMES], played: &[i16; FRAMES]) -> Option<[i16; FRAMES]> {
        let mut out = [0; FRAMES];
        match self {
            Self::Sonora(engine) => {
                let mut unused = [0; FRAME];
                for i in (0..FRAMES).step_by(FRAME) {
                    let frame = i..i + FRAME;
                    engine
                        .process_render_i16(&played[frame.clone()], &mut unused)
                        .ok()?;
                    engine
                        .process_capture_i16(&raw[frame.clone()], &mut out[frame])
                        .ok()?;
                }
            }
            Self::Dtln(engine) => engine.process(raw, played, &mut out),
        }
        Some(out)
    }
}

/// Début d'un bloc et ses échantillons.
type Played = (Instant, [i16; FRAMES]);

/// Son joué par l'ordinateur, partagé entre les deux fils de conversion.
#[derive(Clone)]
pub(super) struct Reference(Arc<Mutex<VecDeque<Played>>>);

impl Reference {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(VecDeque::with_capacity(KEPT))))
    }

    pub fn push(&self, block: &Block) {
        let mut kept = crate::sync::lock(&self.0);
        if kept.len() == KEPT {
            kept.pop_front();
        }
        kept.push_back((block.stamp.start, block.pcm));
    }

    /// Bloc joué à cet instant, ou silence s'il manque.
    fn at(&self, time: Instant) -> [i16; FRAMES] {
        let mut kept = crate::sync::lock(&self.0);
        while kept.front().is_some_and(|(at, _)| *at + PERIOD <= time) {
            kept.pop_front();
        }
        kept.front()
            .filter(|(at, _)| *at <= time)
            .map_or([0; FRAMES], |(_, pcm)| *pcm)
    }
}

pub(super) struct Canceller {
    reference: Reference,
    held: VecDeque<Block>,
    method: Method,
    engine: Option<Engine>,
    treated: u64,
    /// Blocs de parole devenus du silence : autant de moins pour Whisper.
    silenced: u64,
}

impl Canceller {
    pub fn new(reference: Reference, method: Method) -> Self {
        Self {
            reference,
            held: VecDeque::with_capacity(HOLD + 1),
            method,
            engine: catch_unwind(|| Engine::new(method)).ok(),
            treated: 0,
            silenced: 0,
        }
    }

    /// Rend les blocs dans l'ordre, avec un retard fixe et leur horodatage d'origine.
    pub fn push(&mut self, block: Block) -> Option<Block> {
        self.held.push_back(block);
        if self.held.len() <= HOLD {
            return None;
        }
        self.next()
    }

    /// Fin du flux : les blocs encore retenus, un par un.
    pub fn next(&mut self) -> Option<Block> {
        let mut block = self.held.pop_front()?;
        let Some(engine) = &mut self.engine else {
            return Some(block);
        };
        let played = self.reference.at(block.stamp.start + LEAD);
        let raw = &block.pcm;
        let clean = catch_unwind(AssertUnwindSafe(|| engine.clean(raw, &played)));
        match clean {
            Ok(Some(pcm)) => {
                self.treated += 1;
                self.silenced += u64::from(is_speech(&block.pcm) && !is_speech(&pcm));
                block.pcm = pcm;
            }
            _ => {
                self.engine = None;
                crate::log::warn("capture.echo_abandonne", &[]);
            }
        }
        Some(block)
    }

    pub fn report(&self) {
        crate::log::info(
            "capture.echo",
            &[
                ("methode", self.method.key().into()),
                ("actif", self.engine.is_some().into()),
                ("blocs_traites", self.treated.into()),
                ("parole_retiree", self.silenced.into()),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::pcm::Stamp;

    /// Voix de synthèse de 4,1 s, déjà livrée pour mesurer Whisper.
    fn voice() -> Vec<i16> {
        let bytes: &[u8] = include_bytes!("../speech/extrait.pcm");
        let pairs = bytes.as_chunks().0.iter();
        pairs.map(|b| i16::from_le_bytes(*b)).collect()
    }

    fn block(origin: Instant, sequence: usize, samples: &[i16; FRAMES]) -> Block {
        let start = origin + PERIOD * sequence as u32;
        Block {
            stamp: Stamp {
                sequence: sequence as u64,
                start,
                received: start + PERIOD,
            },
            pcm: *samples,
            peak: 0.0,
        }
    }

    /// Les deux flux avancent ensemble, comme en réunion.
    fn run(canceller: &mut Canceller, mic: &[i16], played: &[i16]) -> Vec<Block> {
        let origin = Instant::now();
        let mut out = Vec::new();
        let blocks = mic.as_chunks().0.iter().zip(played.as_chunks().0);
        for (n, (m, p)) in blocks.enumerate() {
            canceller.reference.push(&block(origin, n, p));
            out.extend(canceller.push(block(origin, n, m)));
        }
        while let Some(block) = canceller.next() {
            out.push(block);
        }
        let expected = mic.len() / FRAMES;
        assert_eq!(out.len(), expected, "aucun bloc perdu à la fin");
        assert!((0..expected).all(|n| out[n].stamp.sequence == n as u64));
        out
    }

    fn spoken<'a>(blocks: impl Iterator<Item = &'a [i16; FRAMES]>) -> usize {
        blocks.filter(|b| is_speech(b)).count()
    }

    #[test]
    fn echo_retire_quel_que_soit_le_decalage_des_flux() {
        let played = voice().repeat(3);
        let settled = 3 * RATE;
        // Décalage négatif : le micro est livré avant le son joué.
        let cases = [-60_i64, 0, 120, 300].into_iter();
        for (lag_ms, method) in cases.flat_map(|lag| Method::ALL.map(|m| (lag, m))) {
            let lag = lag_ms * RATE as i64 / 1000;
            let mic: Vec<i16> = (0..played.len() as i64)
                .map(|i| {
                    let at = usize::try_from(i - lag).ok();
                    at.and_then(|i| played.get(i)).map_or(0, |s| s / 2)
                })
                .collect();
            let mut canceller = Canceller::new(Reference::new(), method);
            let out = run(&mut canceller, &mic, &played);
            let before = spoken(mic[settled..].as_chunks().0.iter());
            let after = spoken(out[settled / FRAMES..].iter().map(|b| &b.pcm));
            assert!(before > 200);
            assert!(
                after * 20 < before,
                "{method:?}, {lag_ms} ms : {after} sur {before}"
            );
        }
    }

    #[test]
    fn voix_de_la_personne_gardee_si_rien_n_est_joue() {
        let mic = voice().repeat(2);
        for method in Method::ALL {
            let mut canceller = Canceller::new(Reference::new(), method);
            let out = run(&mut canceller, &mic, &vec![0; mic.len()]);
            let before = spoken(mic.as_chunks().0.iter());
            let after = spoken(out.iter().map(|b| &b.pcm));
            assert!(
                after * 100 >= before * 95,
                "{method:?} : {after} sur {before}"
            );
        }
    }

    #[test]
    fn son_brut_si_l_annuleur_est_en_echec() {
        let mic = voice();
        let mut canceller = Canceller::new(Reference::new(), Method::Sonora);
        canceller.engine = None;
        let out = run(&mut canceller, &mic, &mic);
        let pcm: Vec<i16> = out.iter().flat_map(|b| b.pcm).collect();
        assert_eq!(pcm, mic[..pcm.len()]);
    }

    #[test]
    fn reference_absente_ou_bornee() {
        let reference = Reference::new();
        let origin = Instant::now();
        assert_eq!(reference.at(origin), [0; FRAMES]);
        for n in 0..KEPT + 50 {
            reference.push(&block(origin, n, &[n as i16; FRAMES]));
        }
        assert_eq!(reference.0.lock().unwrap().len(), KEPT);
        assert_eq!(reference.at(origin + PERIOD * 60)[0], 60);
        assert_eq!(reference.at(origin + PERIOD * 500), [0; FRAMES]);
    }
}
