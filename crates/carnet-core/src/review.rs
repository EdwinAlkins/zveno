//! Sélection en mémoire et résolution des preuves avant relecture humaine.

use std::collections::BTreeSet;

#[derive(Clone, Copy)]
pub enum Origin {
    FinalSegment { start_s: u64 },
    Note { private: bool },
}

#[derive(Clone, Copy)]
pub struct Source<'a> {
    pub session: &'a str,
    pub id: &'a str,
    pub revision: u64,
    pub origin: Origin,
    pub text: &'a str,
}

pub struct Citation<'a> {
    pub id: &'a str,
    pub revision: u64,
    pub quote: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProofError {
    WrongSession,
    AmbiguousId,
    MissingSource,
    StaleRevision,
    InvalidQuote,
}

/// Seules les sources sélectionnées et partageables sont accessibles à la réponse.
pub struct Preview<'a> {
    session: &'a str,
    sources: Vec<Source<'a>>,
}

impl<'a> Preview<'a> {
    pub fn from_selection(
        session: &'a str,
        selected: impl IntoIterator<Item = Source<'a>>,
    ) -> Result<Self, ProofError> {
        let mut sources = Vec::new();
        let mut ids = BTreeSet::new();
        for source in selected {
            if source.session != session {
                return Err(ProofError::WrongSession);
            }
            if !ids.insert(source.id) {
                return Err(ProofError::AmbiguousId);
            }
            if !matches!(source.origin, Origin::Note { private: true }) {
                sources.push(source);
            }
        }
        Ok(Self { session, sources })
    }

    pub fn sources(&self) -> impl Iterator<Item = &Source<'a>> {
        self.sources.iter()
    }

    /// Une correspondance textuelle ne garantit pas la justesse de l'interprétation.
    pub fn resolve(
        &self,
        session: &str,
        citation: &Citation<'_>,
    ) -> Result<&Source<'a>, ProofError> {
        if session != self.session {
            return Err(ProofError::WrongSession);
        }
        let source = self
            .sources
            .iter()
            .find(|source| source.id == citation.id)
            .ok_or(ProofError::MissingSource)?;
        if citation.revision != source.revision {
            return Err(ProofError::StaleRevision);
        }
        if citation.quote.trim().is_empty() || !source.text.contains(citation.quote) {
            return Err(ProofError::InvalidQuote);
        }
        Ok(source)
    }
}
