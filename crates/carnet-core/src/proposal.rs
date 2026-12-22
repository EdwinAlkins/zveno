//! Propositions générées, état de revue et preuves versionnées (ADR 004).
//!
//! Une proposition ne modifie jamais une note. Chaque preuve désigne une révision précise
//! d'un bloc humain ou d'un segment final, et un extrait présent mot pour mot.

use crate::note::{
    Block, BlockId, NoteId, Notebook, Revision, RevisionNumber, SessionId, Visibility,
};
use crate::transcript::{Segment, SegmentId, Stability, Transcript};

identifier!(
    /// Identité d'une proposition, stable entre relectures.
    ProposalId
);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceRef {
    Block {
        note: NoteId,
        block: BlockId,
        revision: RevisionNumber,
    },
    Segment {
        segment: SegmentId,
        revision: RevisionNumber,
    },
}

impl SourceRef {
    /// Même bloc ou même segment, quelle que soit la révision citée.
    pub fn same_source(&self, other: &SourceRef) -> bool {
        match (self, other) {
            (
                SourceRef::Block { note, block, .. },
                SourceRef::Block {
                    note: other_note,
                    block: other_block,
                    ..
                },
            ) => note == other_note && block == other_block,
            (SourceRef::Segment { segment, .. }, SourceRef::Segment { segment: other, .. }) => {
                segment == other
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evidence {
    pub source: SourceRef,
    pub quote: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Decision,
    OpenQuestion,
    /// Responsable et échéance restent vides tant qu'aucune source ne les établit.
    Action {
        owner: Option<String>,
        due: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review {
    Pending,
    Accepted,
    Rejected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Accept,
    Reject,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EvidenceError {
    EmptyText,
    NoEvidence,
    /// Identifiant inconnu dans toutes les séances fournies.
    UnknownSource,
    /// Identifiant connu, mais d'une autre séance.
    WrongSession,
    UnknownRevision,
    /// Révision d'un segment encore provisoire.
    NotStabilized,
    /// Bloc privé : jamais transmis, donc jamais citable.
    PrivateSource,
    /// Extrait vide ou absent du texte de la révision citée.
    InvalidQuote,
    AlreadyReviewed(Review),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proposal {
    id: ProposalId,
    session: SessionId,
    kind: Kind,
    text: String,
    evidence: Vec<Evidence>,
    review: Review,
}

impl Proposal {
    /// Une proposition sans texte ou sans preuve est refusée avant toute relecture.
    pub fn new(
        id: ProposalId,
        session: SessionId,
        kind: Kind,
        text: impl Into<String>,
        evidence: Vec<Evidence>,
    ) -> Result<Self, EvidenceError> {
        let text = text.into();
        if text.trim().is_empty() {
            return Err(EvidenceError::EmptyText);
        }
        if evidence.is_empty() {
            return Err(EvidenceError::NoEvidence);
        }
        Ok(Self {
            id,
            session,
            kind,
            text,
            evidence,
            review: Review::Pending,
        })
    }

    pub fn id(&self) -> &ProposalId {
        &self.id
    }

    pub fn session(&self) -> &SessionId {
        &self.session
    }

    pub fn kind(&self) -> &Kind {
        &self.kind
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn evidence(&self) -> &[Evidence] {
        &self.evidence
    }

    pub fn review(&self) -> Review {
        self.review
    }

    /// Décision explicite et unique. L'acceptation ne compose pas encore de nouvelle version (R03).
    pub fn decide(&mut self, decision: Decision) -> Result<(), EvidenceError> {
        if self.review != Review::Pending {
            return Err(EvidenceError::AlreadyReviewed(self.review));
        }
        self.review = match decision {
            Decision::Accept => Review::Accepted,
            Decision::Reject => Review::Rejected,
        };
        Ok(())
    }
}

/// Propositions qui citent un bloc ou un segment, quelle que soit la révision.
pub fn citing<'p>(
    proposals: &'p [Proposal],
    source: &'p SourceRef,
) -> impl Iterator<Item = &'p Proposal> {
    proposals.iter().filter(move |proposal| {
        proposal
            .evidence
            .iter()
            .any(|evidence| evidence.source.same_source(source))
    })
}

#[derive(Debug)]
pub enum Resolved<'a> {
    Block {
        revision: &'a Revision,
        block: &'a Block,
    },
    Segment(&'a Segment),
}

impl Resolved<'_> {
    pub fn text(&self) -> &str {
        match self {
            Resolved::Block { block, .. } => &block.text,
            Resolved::Segment(segment) => &segment.text,
        }
    }
}

/// Résout les preuves dans les notes et transcriptions connues.
/// Une correspondance textuelle ne garantit pas la justesse de l'interprétation (S03).
pub struct Resolver<'a> {
    notebook: &'a Notebook,
    transcripts: Vec<&'a Transcript>,
}

impl<'a> Resolver<'a> {
    /// `transcripts` couvre toutes les séances connues, pour distinguer un identifiant
    /// étranger d'un identifiant inconnu.
    pub fn new(
        notebook: &'a Notebook,
        transcripts: impl IntoIterator<Item = &'a Transcript>,
    ) -> Self {
        Self {
            notebook,
            transcripts: transcripts.into_iter().collect(),
        }
    }

    pub fn resolve(
        &self,
        session: &SessionId,
        evidence: &Evidence,
    ) -> Result<Resolved<'a>, EvidenceError> {
        let resolved = self.locate(session, &evidence.source)?;
        if evidence.quote.trim().is_empty() || !resolved.text().contains(evidence.quote.as_str()) {
            return Err(EvidenceError::InvalidQuote);
        }
        Ok(resolved)
    }

    /// Trouve la révision citée, avec les mêmes refus que `resolve`, sans vérifier d'extrait.
    pub fn locate(
        &self,
        session: &SessionId,
        source: &SourceRef,
    ) -> Result<Resolved<'a>, EvidenceError> {
        let resolved = match source {
            SourceRef::Block {
                note,
                block,
                revision,
            } => {
                let owner = self
                    .notebook
                    .session(note)
                    .map_err(|_| EvidenceError::UnknownSource)?;
                if owner != session {
                    return Err(EvidenceError::WrongSession);
                }
                let revision = self
                    .notebook
                    .revision(note, *revision)
                    .map_err(|_| EvidenceError::UnknownRevision)?;
                let found = revision
                    .content()
                    .blocks
                    .iter()
                    .find(|candidate| &candidate.id == block)
                    .ok_or(EvidenceError::UnknownSource)?;
                if found.visibility == Visibility::Private {
                    return Err(EvidenceError::PrivateSource);
                }
                Resolved::Block {
                    revision,
                    block: found,
                }
            }
            SourceRef::Segment { segment, revision } => {
                let transcript = self
                    .transcripts
                    .iter()
                    .find(|t| t.session() == session && t.contains(segment));
                let Some(transcript) = transcript else {
                    return Err(if self.transcripts.iter().any(|t| t.contains(segment)) {
                        EvidenceError::WrongSession
                    } else {
                        EvidenceError::UnknownSource
                    });
                };
                let found = transcript
                    .revision(segment, *revision)
                    .ok_or(EvidenceError::UnknownRevision)?;
                if found.stability != Stability::Final {
                    return Err(EvidenceError::NotStabilized);
                }
                Resolved::Segment(found)
            }
        };
        Ok(resolved)
    }

    /// Toutes les preuves d'une proposition, dans sa propre séance. Renvoie la première erreur
    /// avec la position de la preuve fautive.
    pub fn resolve_all(
        &self,
        proposal: &Proposal,
    ) -> Result<Vec<Resolved<'a>>, (usize, EvidenceError)> {
        proposal
            .evidence
            .iter()
            .enumerate()
            .map(|(index, evidence)| {
                self.resolve(&proposal.session, evidence)
                    .map_err(|err| (index, err))
            })
            .collect()
    }
}

/// Vue de relecture. Une seule preuve devenue inaccessible masque tout l'ajout,
/// y compris son résumé qui pourrait lui-même contenir l'extrait retiré.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Inspection {
    Unavailable(ProposalId),
    Visible {
        proposal: Proposal,
        proofs: Vec<Comparison>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comparison {
    pub start_ms: Option<u64>,
    /// Révision courante et texte à comparer avec l'extrait cité, si la source a changé.
    pub changed: Option<(RevisionNumber, String)>,
}

impl Inspection {
    pub fn current(&self) -> Option<&Proposal> {
        match self {
            Self::Visible { proposal, proofs } if proofs.iter().all(|p| p.changed.is_none()) => {
                Some(proposal)
            }
            _ => None,
        }
    }
}

impl Resolver<'_> {
    /// Ne pas confondre l'existence de la preuve historique et sa validité actuelle.
    /// Les nouveaux identifiants issus d'un découpage ou d'une fusion ne sont jamais
    /// déduits par ressemblance du texte.
    pub fn inspect(&self, proposal: Proposal) -> Inspection {
        let session = proposal.session();
        let proofs: Option<Vec<_>> = proposal
            .evidence()
            .iter()
            .map(|e| {
                let historical = self.resolve(session, e).ok()?;
                let (start_ms, changed) = match (&e.source, historical) {
                    (SourceRef::Segment { segment, revision }, Resolved::Segment(s)) => {
                        let current = self
                            .transcripts
                            .iter()
                            .find(|t| t.session() == session && t.contains(segment))?
                            .current(segment)?;
                        if current.stability != Stability::Final {
                            return None;
                        }
                        (
                            Some(s.start_ms),
                            (current.revision != *revision)
                                .then(|| (current.revision, current.text.clone())),
                        )
                    }
                    (SourceRef::Block { note, block, .. }, Resolved::Block { block: old, .. }) => {
                        let current = self.notebook.current(note).ok()?;
                        let found = current.content().blocks.iter().find(|b| b.id == *block)?;
                        if found.visibility == Visibility::Private {
                            return None;
                        }
                        // Une modification d'un bloc voisin ne change pas cette preuve.
                        (
                            None,
                            (found != old).then(|| (current.number(), found.text.clone())),
                        )
                    }
                    _ => return None,
                };
                Some(Comparison { start_ms, changed })
            })
            .collect();
        match proofs {
            Some(proofs) => Inspection::Visible { proposal, proofs },
            None => Inspection::Unavailable(proposal.id().clone()),
        }
    }
}
