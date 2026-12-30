//! Règles du carnet utilisables sans interface ni services externes.

/// Identifiant texte non vide, comparé tel quel.
macro_rules! identifier {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            /// Refuse un identifiant vide ou fait seulement d'espaces. Le texte est conservé tel quel.
            pub fn new(value: impl Into<String>) -> Result<Self, $crate::NoteError> {
                let value = value.into();
                if value.trim().is_empty() {
                    return Err($crate::NoteError::EmptyIdentifier);
                }
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}

pub mod actions;
mod draft;
pub mod lang;
mod note;
mod proposal;
mod transcript;

pub use draft::{Draft, EditSeq, SaveStatus};
pub use note::{
    Applied, AuthorId, Block, BlockId, Change, Command, CommandId, Content, History, Note,
    NoteDate, NoteError, NoteId, Notebook, Pending, ProjectId, Revision, RevisionNumber, SessionId,
    Visibility,
};

pub use proposal::{
    Comparison, Decision, Evidence, EvidenceError, Inspection, Kind, Proposal, ProposalId,
    Resolved, Resolver, Review, SourceRef, citing,
};
pub use transcript::{Segment, SegmentId, Stability, Track, Transcript, TranscriptError};

pub mod capture;
pub mod echo;
pub mod export;
pub mod report;
pub mod review;
pub mod synthesis;
pub mod templates;
