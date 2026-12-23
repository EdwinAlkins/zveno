//! T03 · Un découpeur par piste et par ouverture. Le décodage reste local.
use carnet_core::t;
mod engine;
pub use engine::{Config, Decoder, Whisper, development_target, measure_speed, program_available};

use std::sync::Mutex;
use std::time::Instant;

use crate::capture::pcm::{Block, FRAMES, PERIOD, RATE};
use carnet_core::{RevisionNumber, Segment, SegmentId, SessionId, Stability, Track};

/// En blocs de 20 ms. Le filtre avant la file et le découpeur partagent les mêmes bornes.
pub(crate) const LEAD_BLOCKS: usize = 15;
pub(crate) const QUIET_BLOCKS: usize = 20;
const CONTEXT: usize = LEAD_BLOCKS * FRAMES;
const SILENCE: usize = QUIET_BLOCKS * FRAMES;
const MAX: usize = RATE * 20;
/// Une fenêtre neuve close par le silence avec moins de 200 ms de parole est un bruit bref
/// (clic, souffle, frappe). Whisper y invente souvent « Merci. » : ne pas la décoder.
const MIN_VOICED: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Final {
    pub session: SessionId,
    pub segment: Segment,
    pub end_ms: u64,
}

pub struct Stream<'a, D: Decoder> {
    decoder: &'a Mutex<D>,
    session: SessionId,
    instance: String,
    track: Track,
    origin: Instant,
    next: Option<u64>,
    number: u64,
    audio: Vec<i16>,
    speech_start: Option<Instant>,
    last_voice: Option<Instant>,
    quiet: usize,
    voiced: usize,
    pub(crate) cpu_fallback: bool,
    /// Début et fin de la dernière parole envoyée au moteur, même sans résultat.
    pub(crate) attempt: Option<(Instant, Instant)>,
    previous: String,
}

impl<'a, D: Decoder> Stream<'a, D> {
    pub fn new(
        decoder: &'a Mutex<D>,
        session: SessionId,
        instance: String,
        track: Track,
        origin: Instant,
    ) -> Self {
        Self {
            decoder,
            session,
            instance,
            track,
            origin,
            next: None,
            number: 0,
            audio: Vec::with_capacity(MAX),
            speech_start: None,
            last_voice: None,
            quiet: 0,
            voiced: 0,
            cpu_fallback: false,
            attempt: None,
            previous: String::new(),
        }
    }

    /// Une discontinuité interrompt aussi le contexte. Un doublon n'allonge pas la fenêtre.
    pub fn push(&mut self, block: Block) -> Result<Option<Final>, &'static str> {
        self.push_buffered(block, || false)
    }

    /// Si le moteur a du retard, une reprise déjà en file peut finir la même phrase.
    /// Ne jamais attendre du son futur pour prendre cette décision.
    pub(crate) fn push_buffered(
        &mut self,
        block: Block,
        resumes: impl FnOnce() -> bool,
    ) -> Result<Option<Final>, &'static str> {
        let seq = block.stamp.sequence;
        if self.next.is_some_and(|next| seq < next) {
            return Ok(None);
        }
        // Après un trou le bloc courant ouvre une nouvelle fenêtre. Le garder
        // même si le dernier décodage de la fenêtre précédente a échoué.
        let preceding = if self.next.is_some_and(|next| seq > next) {
            self.finish()
        } else {
            Ok(None)
        };
        self.next = Some(seq + 1);
        // Seuil d'énergie expérimental, à qualifier sur les voix du poste. Partagé avec le
        // tampon de forte charge, qui condense le silence selon la même règle.
        let speech = crate::capture::backlog::is_speech(&block.pcm);
        if speech {
            self.speech_start.get_or_insert(block.stamp.start);
            self.last_voice = Some(block.stamp.start + PERIOD);
            self.quiet = 0;
            self.voiced += 1;
            // Charger le modèle pendant la première phrase. Si l'autre piste le
            // charge ou décode déjà, ne pas attendre la libération du verrou.
            if self.voiced == MIN_VOICED
                && let Ok(mut decoder) = self.decoder.try_lock()
            {
                decoder.warm_up();
            }
        } else {
            self.quiet += FRAMES;
        }
        self.audio.extend_from_slice(&block.pcm);
        if self.speech_start.is_none() {
            if self.audio.len() > CONTEXT {
                self.audio.drain(..self.audio.len() - CONTEXT);
            }
            if self.quiet >= SILENCE {
                self.previous.clear();
            }
        } else if self.quiet >= SILENCE && self.voiced < MIN_VOICED && self.previous.is_empty() {
            // Bruit bref : revenir à l'attente en gardant seulement le contexte.
            self.speech_start = None;
            self.last_voice = None;
            self.voiced = 0;
            self.audio.drain(..self.audio.len().saturating_sub(CONTEXT));
        } else if self.quiet >= SILENCE
            && (self.audio.len() == MAX || self.quiet >= SILENCE + CONTEXT || !resumes())
        {
            return self.finish();
        } else if self.audio.len() == MAX {
            return self.emit(true);
        }
        preceding
    }

    /// Arrêt, pause ou trou. Ne jamais fabriquer de segment avec le contexte seul.
    pub fn finish(&mut self) -> Result<Option<Final>, &'static str> {
        let result = self.emit(false);
        self.audio.clear();
        self.previous.clear();
        self.quiet = 0;
        result
    }

    fn emit(&mut self, overlap: bool) -> Result<Option<Final>, &'static str> {
        let Some(start) = self.speech_start.take() else {
            return Ok(None);
        };
        let end = self.last_voice.take().unwrap();
        self.attempt = Some((start, end));
        self.voiced = 0;
        let mut decoder = self
            .decoder
            .lock()
            .map_err(|_| t!("Décodeur interrompu", "Decoder interrupted"))?;
        // Une seule reprise, sur le même PCM encore en mémoire.
        let decoded = decoder
            .decode(&self.audio)
            .or_else(|_| decoder.decode(&self.audio));
        self.cpu_fallback = decoder.cpu_fallback();
        drop(decoder);
        let previous = std::mem::take(&mut self.previous);
        if overlap {
            self.audio.drain(..MAX - CONTEXT);
        } else {
            self.audio.clear();
        }
        let decoded = decoded?;
        if decoded.trim().is_empty() {
            return Err(t!(
                "Parole détectée sans texte",
                "Speech detected but no text"
            ));
        }
        let text = without_overlap(&previous, &decoded);
        if overlap {
            self.previous = decoded;
        }
        if text.is_empty() {
            return Ok(None);
        }
        let track = match self.track {
            Track::Microphone => "micro",
            Track::Output => "sortie",
        };
        let id = SegmentId::new(format!("{}-{track}-{}", self.instance, self.number)).unwrap();
        self.number += 1;
        let ms = |t: Instant| t.duration_since(self.origin).as_millis() as u64;
        Ok(Some(Final {
            session: self.session.clone(),
            segment: Segment {
                id,
                revision: RevisionNumber::FIRST,
                track: self.track,
                start_ms: ms(start),
                stability: Stability::Final,
                text,
            },
            end_ms: ms(end),
        }))
    }
}

fn without_overlap(previous: &str, decoded: &str) -> String {
    if previous.is_empty() {
        return decoded.trim().to_owned();
    }
    let before: Vec<_> = previous.split_whitespace().collect();
    let after: Vec<_> = decoded.split_whitespace().collect();
    let common = (1..=8.min(before.len()).min(after.len()))
        .rev()
        .find(|&n| before[before.len() - n..] == after[..n])
        .unwrap_or_default();
    after[common..].join(" ")
}
