//! Sans casque, le micro reprend les participants. Retirer leur voix avant la transcription,
//! avec le son que l'ordinateur joue comme référence. `zveno_core::echo` compare ensuite les
//! textes et masque ce qui passe encore.
//!
//! Le traitement vit sur le fil de conversion du micro, jamais sur celui du pilote. Au moindre
//! échec, le son brut continue : mieux vaut un doublon qu'une parole perdue.
//!
//! Personne n'écoute ce son : il attend une seconde, ce qui permet de mesurer le retard de
//! l'écho avant de le retirer.
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};

use super::align::{Aligner, History};
use super::backlog::is_speech;
use super::pcm::{Block, FRAMES, PERIOD, RATE};
use crate::log::{Every, Value};

/// Attente du micro : le son joué du même instant est arrivé, et le retard est mesuré (1 s).
const HOLD: usize = 50;
/// Son gardé pour mesurer le retard, en secondes.
const KEPT: usize = 5;
/// Sonora travaille par trames de 10 ms.
const FRAME: usize = RATE / 100;
const MS: i64 = RATE as i64 / 1000;
/// Au casque, l'écho doit être mesuré autant de fois de suite avant d'être retiré.
const PROOFS: u32 = 3;
/// L'écho dure un peu après le son joué (300 ms).
const TAIL: u32 = 15;
/// Au-delà, les réalignements sont seulement comptés dans le journal.
const LOGGED: u64 = 50;

/// Les méthodes à l'essai, au choix dans les Réglages.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    /// AEC3 de WebRTC : très léger.
    #[default]
    Sonora,
    /// Petit modèle : garde mieux la voix quand deux personnes parlent ensemble.
    Dtln,
    /// Son brut, mesuré pour servir de comparaison.
    Off,
}

impl Method {
    pub const ALL: [Self; 3] = [Self::Sonora, Self::Dtln, Self::Off];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Sonora => "sonora",
            Self::Dtln => "dtln",
            Self::Off => "aucune",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.key() == key)
    }

    /// Avance donnée au son joué sur son écho. Un écho qui précéderait son origine ne pourrait
    /// pas être retiré.
    const fn ahead(self) -> i64 {
        match self {
            Self::Sonora => 80 * MS,
            Self::Dtln => zveno_dtln::Canceller::AHEAD as i64,
            Self::Off => 0,
        }
    }

    /// Écart que la méthode rattrape seule. Sonora suit le retard elle-même, et la déplacer
    /// lui fait tout réapprendre.
    fn follows(self, gap: i64) -> bool {
        match self {
            Self::Sonora => (-40 * MS..=150 * MS).contains(&gap),
            Self::Dtln | Self::Off => gap.abs() <= 8 * MS,
        }
    }
}

enum Engine {
    Sonora(Box<AudioProcessing>),
    Dtln(Box<zveno_dtln::Canceller>),
}

impl Engine {
    fn new(method: Method) -> Option<Self> {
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
                Some(Self::Sonora(Box::new(engine)))
            }
            Method::Dtln => Some(Self::Dtln(Box::default())),
            Method::Off => None,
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

/// Son joué par l'ordinateur, partagé entre les deux fils de conversion.
#[derive(Clone)]
pub(super) struct Reference {
    /// Origine commune des positions des deux flux.
    epoch: Instant,
    played: Arc<Mutex<History>>,
}

impl Reference {
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            played: Arc::new(Mutex::new(History::new(KEPT))),
        }
    }

    /// Un bloc de 20 ms avance toujours de 320 positions exactement.
    fn position(&self, block: &Block) -> i64 {
        let since = block.stamp.start.saturating_duration_since(self.epoch);
        (since.as_nanos() * MS as u128 / 1_000_000) as i64
    }

    pub fn push(&self, block: &Block) {
        let at = self.position(block);
        crate::sync::lock(&self.played).write(at, &block.pcm);
    }
}

/// Ce que l'annulation a fait, en blocs de 20 ms. Rien ici ne permet de retrouver une parole.
#[derive(Clone, Copy, Default)]
struct Meter {
    blocks: u64,
    /// Les participants parlent, ou viennent de parler.
    played: u64,
    /// Parole dans le micro à ce moment-là, avant et après : écho, ou deux voix ensemble.
    heard: u64,
    left: u64,
    /// Parole dans le micro quand les participants se taisent, avant et après : la personne.
    alone: u64,
    kept: u64,
    /// Énergies pendant `played`.
    before: f64,
    after: f64,
    source: f64,
    treated: u64,
    spent: Duration,
    slowest: Duration,
    /// Blocs dont le calcul a duré plus longtemps que leur son.
    late: u64,
    /// Plus longue mesure du retard, sur le même fil.
    measure: Duration,
}

fn energy(pcm: &[i16; FRAMES]) -> f64 {
    pcm.iter().map(|s| f64::from(*s).powi(2)).sum()
}

/// Rapport en décibels, borné pour rester lisible.
fn decibels(a: f64, b: f64) -> i64 {
    (10. * ((a + 1.) / (b + 1.)).log10())
        .round()
        .clamp(-99., 99.) as i64
}

impl Meter {
    fn fields(&self) -> [(&'static str, Value); 14] {
        let full = (self.played * FRAMES as u64) as f64 * 32_768f64.powi(2);
        let mean = self.spent.as_micros() / u128::from(self.treated.max(1));
        [
            ("blocs", self.blocks.into()),
            ("blocs_traites", self.treated.into()),
            ("autres_parlent", self.played.into()),
            ("micro_pendant_autres", self.heard.into()),
            ("reste_pendant_autres", self.left.into()),
            ("micro_seul", self.alone.into()),
            ("garde_seul", self.kept.into()),
            ("niveau_joue_db", decibels(self.source, full).into()),
            ("niveau_micro_db", decibels(self.before, full).into()),
            ("attenuation_db", decibels(self.before, self.after).into()),
            ("calcul_moyen_us", (mean as u64).into()),
            ("calcul_max_us", (self.slowest.as_micros() as u64).into()),
            ("blocs_lents", self.late.into()),
            ("mesure_max_us", (self.measure.as_micros() as u64).into()),
        ]
    }
}

pub(super) struct Canceller {
    reference: Reference,
    mic: History,
    held: VecDeque<Block>,
    aligner: Aligner,
    method: Method,
    engine: Option<Engine>,
    /// Faux au casque tant qu'aucun écho n'est mesuré.
    active: bool,
    proofs: u32,
    /// Dernier retard sûr, et le premier : leur écart trahit deux horloges différentes.
    delay: Option<i64>,
    first: Option<i64>,
    /// Retard appliqué au son joué.
    applied: i64,
    moves: u64,
    tail: u32,
    period: Meter,
    total: Meter,
    every: Every,
}

impl Canceller {
    /// `headphones` : sortie qui se déclare comme un casque. Ce n'est qu'un indice, des
    /// enceintes peuvent être branchées sur cette prise.
    pub fn new(reference: Reference, method: Method, headphones: bool) -> Self {
        let mut every = Every::new(Duration::from_secs(30));
        every.due();
        let engine = catch_unwind(|| Engine::new(method)).unwrap_or_default();
        crate::log::info(
            "capture.echo_debut",
            &[
                ("methode", method.key().into()),
                ("prete", (engine.is_some() || method == Method::Off).into()),
                ("casque_declare", headphones.into()),
            ],
        );
        Self {
            reference,
            mic: History::new(KEPT),
            held: VecDeque::with_capacity(HOLD + 1),
            aligner: Aligner::new(),
            method,
            engine,
            active: !headphones,
            proofs: 0,
            delay: None,
            first: None,
            applied: 0,
            moves: 0,
            tail: 0,
            period: Meter::default(),
            total: Meter::default(),
            every,
        }
    }

    /// Rend les blocs dans l'ordre, avec un retard fixe et leur horodatage d'origine.
    pub fn push(&mut self, block: Block) -> Option<Block> {
        self.mic.write(self.reference.position(&block), &block.pcm);
        self.held.push_back(block);
        let played = &self.reference.played;
        let start = Instant::now();
        let measured = self
            .aligner
            .measure(&self.mic, |read| read(&crate::sync::lock(played)));
        for m in [&mut self.period, &mut self.total] {
            m.measure = m.measure.max(start.elapsed());
        }
        if let Some(delay) = measured {
            self.heard_at(delay);
        }
        if self.every.due() {
            self.write("capture.echo_mesure", &self.period);
            self.period = Meter::default();
        }
        if self.held.len() <= HOLD {
            return None;
        }
        self.next()
    }

    /// Un retard sûr vient d'être mesuré : un écho existe, à cet endroit.
    fn heard_at(&mut self, delay: i64) {
        let steady = self.delay.is_some_and(|d| (d - delay).abs() <= 10 * MS);
        self.proofs = if steady { self.proofs + 1 } else { 1 };
        self.first.get_or_insert(delay);
        self.delay = Some(delay);
        if !self.active && self.proofs >= PROOFS {
            self.active = true;
            let fields = [("retard_ms", (delay / MS).into())];
            crate::log::info("capture.echo_au_casque", &fields);
        }
        let gap = delay - self.applied;
        if self.method.follows(gap) {
            return;
        }
        // Une petite dérive ne trouble pas le modèle, un saut si.
        if let Some(Engine::Dtln(engine)) = &mut self.engine
            && gap.abs() > 20 * MS
        {
            engine.forget();
        }
        self.moves += 1;
        if self.moves <= LOGGED {
            crate::log::info(
                "capture.echo_recalage",
                &[
                    ("position_ms", (self.mic.end() / MS).into()),
                    ("avant_ms", (self.applied / MS).into()),
                    ("apres_ms", (delay / MS).into()),
                    ("nettete", (self.aligner.counts.height as i64).into()),
                ],
            );
        }
        self.applied = delay;
    }

    /// Fin du flux : les blocs encore retenus, un par un.
    pub fn next(&mut self) -> Option<Block> {
        let mut block = self.held.pop_front()?;
        let at = self.reference.position(&block);
        let (heard, played) = {
            let history = crate::sync::lock(&self.reference.played);
            let echo = at - self.delay.unwrap_or(self.applied);
            let source = at - self.applied + self.method.ahead();
            (history.block(echo), history.block(source))
        };
        let raw = block.pcm;
        let mut spent = None;
        if self.active
            && let Some(engine) = &mut self.engine
        {
            let start = Instant::now();
            match catch_unwind(AssertUnwindSafe(|| engine.clean(&raw, &played))) {
                Ok(Some(pcm)) => {
                    block.pcm = pcm;
                    spent = Some(start.elapsed());
                }
                _ => {
                    self.engine = None;
                    let fields = [("position_ms", (at / MS).into())];
                    crate::log::warn("capture.echo_abandonne", &fields);
                }
            }
        }
        self.count(&heard, &raw, &block.pcm, spent);
        Some(block)
    }

    fn count(
        &mut self,
        heard: &[i16; FRAMES],
        raw: &[i16; FRAMES],
        out: &[i16; FRAMES],
        spent: Option<Duration>,
    ) {
        self.tail = if is_speech(heard) {
            TAIL
        } else {
            self.tail.saturating_sub(1)
        };
        let (before, after) = (u64::from(is_speech(raw)), u64::from(is_speech(out)));
        for m in [&mut self.period, &mut self.total] {
            m.blocks += 1;
            if self.tail > 0 {
                m.played += 1;
                m.heard += before;
                m.left += after;
                m.source += energy(heard);
                m.before += energy(raw);
                m.after += energy(out);
            } else {
                m.alone += before;
                m.kept += before & after;
            }
            if let Some(spent) = spent {
                m.treated += 1;
                m.spent += spent;
                m.slowest = m.slowest.max(spent);
                m.late += u64::from(spent > PERIOD);
            }
        }
    }

    fn write(&self, event: &'static str, meter: &Meter) {
        let counts = self.aligner.counts;
        let mut fields = vec![
            ("methode", self.method.key().into()),
            ("actif", (self.active && self.engine.is_some()).into()),
            ("position_ms", (self.mic.end() / MS).into()),
            ("mesures", counts.tried.into()),
            ("mesures_sures", counts.sure.into()),
            ("nettete", (counts.height as i64).into()),
            ("recalages", self.moves.into()),
            ("retard_applique_ms", (self.applied / MS).into()),
        ];
        if let (Some(first), Some(last)) = (self.first, self.delay) {
            fields.push(("retard_ms", (last / MS).into()));
            fields.push(("retard_premier_ms", (first / MS).into()));
        }
        fields.extend(meter.fields());
        crate::log::info(event, &fields);
    }

    pub fn report(&self) {
        self.write("capture.echo_bilan", &self.total);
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

    fn canceller(method: Method, headphones: bool) -> Canceller {
        Canceller::new(Reference::new(), method, headphones)
    }

    /// Écho deux fois plus faible, `lag(i)` échantillons après le son joué.
    fn echo(played: &[i16], lag: impl Fn(i64) -> i64) -> Vec<i16> {
        let at = |i: i64| usize::try_from(i - lag(i)).ok();
        (0..played.len() as i64)
            .map(|i| at(i).and_then(|i| played.get(i)).map_or(0, |s| s / 2))
            .collect()
    }

    /// Blocs de parole avant et après, à partir de `settled` secondes.
    fn compared(mic: &[i16], out: &[Block], settled: usize) -> (usize, usize) {
        let from = settled * RATE / FRAMES;
        (
            spoken(mic.as_chunks().0[from..].iter()),
            spoken(out[from..].iter().map(|b| &b.pcm)),
        )
    }

    const CLEANING: [Method; 2] = [Method::Sonora, Method::Dtln];

    #[test]
    fn echo_retire_quel_que_soit_le_decalage_des_flux() {
        let played = voice().repeat(3);
        // Décalage négatif : le micro est livré avant le son joué.
        for lag_ms in [-400, -120, -60, 0, 120, 300, 600] {
            for method in CLEANING {
                let mic = echo(&played, |_| lag_ms * MS);
                let mut canceller = canceller(method, false);
                let out = run(&mut canceller, &mic, &played);
                let (before, after) = compared(&mic, &out, 3);
                let measured = canceller.delay.unwrap();
                assert!(
                    (measured - lag_ms * MS).abs() <= MS,
                    "{lag_ms} : {measured}"
                );
                assert!(before > 200);
                assert!(
                    after * 20 < before,
                    "{method:?}, {lag_ms} ms : {after} sur {before}"
                );
            }
        }
    }

    #[test]
    fn retard_suivi_quand_il_change_en_cours_de_reunion() {
        let played = voice().repeat(5);
        // Un périphérique se décale de 250 ms après 8 s.
        let mic = echo(
            &played,
            |i| if i < 8 * RATE as i64 { 100 } else { -150 } * MS,
        );
        for method in CLEANING {
            let mut canceller = canceller(method, false);
            let out = run(&mut canceller, &mic, &played);
            let (before, after) = compared(&mic, &out, 11);
            assert!(after * 20 < before, "{method:?} : {after} sur {before}");
            assert!(canceller.moves <= 4, "{method:?} : {}", canceller.moves);
        }
    }

    #[test]
    fn au_casque_le_son_reste_brut_sauf_si_un_echo_est_mesure() {
        let played = voice().repeat(3);
        let mut own = played.clone();
        own.reverse();
        let mut quiet = canceller(Method::Sonora, true);
        let out = run(&mut quiet, &own, &played);
        assert!(
            !quiet.active
                && out
                    .iter()
                    .zip(own.as_chunks().0)
                    .all(|(b, raw)| b.pcm == *raw)
        );
        // Des enceintes branchées sur la prise casque.
        let mic = echo(&played, |_| 40 * MS);
        let mut loud = canceller(Method::Sonora, true);
        let out = run(&mut loud, &mic, &played);
        let (before, after) = compared(&mic, &out, 5);
        assert!(loud.active && after * 20 < before, "{after} sur {before}");
    }

    #[test]
    fn voix_de_la_personne_gardee_si_rien_n_est_joue() {
        let mic = voice().repeat(2);
        for method in CLEANING {
            let mut canceller = canceller(method, false);
            let out = run(&mut canceller, &mic, &vec![0; mic.len()]);
            let (before, after) = compared(&mic, &out, 0);
            assert!(
                after * 100 >= before * 95,
                "{method:?} : {after} sur {before}"
            );
            let total = canceller.total;
            assert_eq!((total.alone, total.played), (before as u64, 0));
            assert_eq!(
                canceller.aligner.counts.tried, 0,
                "rien à comparer au silence"
            );
        }
    }

    #[test]
    fn son_brut_sans_methode_ou_si_l_annuleur_est_en_echec() {
        let mic = voice();
        for method in [Method::Off, Method::Sonora] {
            let mut canceller = canceller(method, false);
            canceller.engine = None;
            let out = run(&mut canceller, &mic, &mic);
            let pcm: Vec<i16> = out.iter().flat_map(|b| b.pcm).collect();
            assert_eq!(pcm, mic[..pcm.len()]);
            // Le journal mesure quand même l'écho resté là.
            let total = canceller.total;
            assert_eq!((total.treated, total.left), (0, total.heard));
            assert!(total.heard > 0 && canceller.delay == Some(0));
        }
    }

    #[test]
    fn son_joue_absent_ou_trop_ancien_rendu_en_silence() {
        let reference = Reference::new();
        let read = |at| crate::sync::lock(&reference.played).block(at);
        assert_eq!(read(0), [0; FRAMES]);
        // Cinq secondes gardées, et un trou de deux blocs.
        for n in (0..400).filter(|n| !(300..302).contains(n)) {
            reference.push(&block(reference.epoch, n, &[n as i16; FRAMES]));
        }
        let at = |n: i64| n * FRAMES as i64;
        assert_eq!(read(at(399)), [399; FRAMES]);
        assert_eq!(read(at(301)), [0; FRAMES]);
        assert_eq!((read(at(400)), read(at(100))), ([0; FRAMES], [0; FRAMES]));
    }
}
