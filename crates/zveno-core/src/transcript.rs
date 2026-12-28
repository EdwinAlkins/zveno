//! Segments de transcription d'une séance, versionnés comme les notes.
//!
//! Modèle minimal pour R01 : la stabilisation et la clé complète d'un segment
//! (instance de capture, piste, séquence) arrivent en T03.

use std::collections::BTreeMap;

use crate::note::{RevisionNumber, SessionId};

identifier!(
    /// Identité stable d'un segment dans sa séance.
    SegmentId
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Track {
    Microphone,
    Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stability {
    /// Texte provisoire du moteur : jamais citable.
    Hypothesis,
    /// Texte stabilisé, éventuellement corrigé par une révision ultérieure.
    Final,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    pub id: SegmentId,
    pub revision: RevisionNumber,
    pub track: Track,
    pub start_ms: u64,
    pub stability: Stability,
    pub text: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TranscriptError {
    /// Les révisions d'un segment se suivent à partir de 1.
    UnexpectedRevision { expected: RevisionNumber },
}

pub struct Transcript {
    session: SessionId,
    segments: BTreeMap<SegmentId, Vec<Segment>>,
}

impl Transcript {
    pub fn new(session: SessionId) -> Self {
        Self {
            session,
            segments: BTreeMap::new(),
        }
    }

    pub fn session(&self) -> &SessionId {
        &self.session
    }

    /// Ajoute la révision suivante d'un segment. Les révisions antérieures restent lisibles.
    pub fn record(&mut self, segment: Segment) -> Result<(), TranscriptError> {
        let revisions = self.segments.entry(segment.id.clone()).or_default();
        let expected = RevisionNumber::new(revisions.len() as u64 + 1).expect("non nul");
        if segment.revision != expected {
            if revisions.is_empty() {
                self.segments.remove(&segment.id);
            }
            return Err(TranscriptError::UnexpectedRevision { expected });
        }
        revisions.push(segment);
        Ok(())
    }

    pub fn contains(&self, id: &SegmentId) -> bool {
        self.segments.contains_key(id)
    }

    pub fn revision(&self, id: &SegmentId, revision: RevisionNumber) -> Option<&Segment> {
        self.segments
            .get(id)?
            .get(revision.get().checked_sub(1)? as usize)
    }

    pub fn current(&self, id: &SegmentId) -> Option<&Segment> {
        self.segments.get(id)?.last()
    }
}
