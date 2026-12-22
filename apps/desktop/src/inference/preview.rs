//! S01 · un aperçu approuve au plus une tentative, sur le double local ou le client gardé (S02).

use carnet_core::SourceRef;
use carnet_core::lang::{Lang, lang};
use carnet_core::synthesis::{RawItem, Selection};

use super::transport::{GenerationError, SynthesisRequest, Transport, generate};
use crate::storage::Store;

/// Paramètres fictifs. Le simulateur n'établit aucune connexion et ne facture rien.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Simulation {
    pub destination: String,
    pub model: String,
    pub max_input_bytes: usize,
    pub micro_euros_per_kb: u32,
}

/// Aucun Clone ni Debug. Les textes restent locaux jusqu'à confirmation explicite.
#[derive(PartialEq, Eq)]
pub struct Preview {
    selection: Selection,
    profile: Simulation,
    parts: Vec<String>,
    pub(crate) sources: Vec<super::Source>,
    /// La consigne et les en-têtes en dépendent : en changer périme l'aperçu.
    pub(crate) lang: Lang,
}

impl Preview {
    pub fn prepare(
        store: &Store,
        selection: &Selection,
        profile: &Simulation,
    ) -> Result<Self, GenerationError> {
        let limit = profile.max_input_bytes;
        if limit == 0 || profile.destination.trim().is_empty() || profile.model.trim().is_empty() {
            return Err(GenerationError::InvalidProfile);
        }
        let texts = store
            .selected_text(selection, profile.destination == super::LOCAL_DESTINATION)
            .map_err(|_| GenerationError::Storage)?
            .filter(|texts| !texts.is_empty())
            .ok_or(GenerationError::SelectionUnavailable)?;
        let mut sources = Vec::new();
        let mut parts = Vec::new();
        let mut part = String::new();
        for ((label, source), text) in selection.entries().zip(texts) {
            if !label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            {
                return Err(GenerationError::SelectionUnavailable);
            }
            let revision = match source {
                SourceRef::Block { revision, .. } | SourceRef::Segment { revision, .. } => revision,
            };
            let prefix = format!("[{label} v{}] ", revision.get());
            let mut rest = text.as_str();
            loop {
                let space = limit.saturating_sub(prefix.len() + 1);
                let end = rest.floor_char_boundary(space);
                if prefix.len() + 1 > limit || (end == 0 && !rest.is_empty()) {
                    return Err(GenerationError::InvalidProfile);
                }
                // Privilégier les frontières de sources. Répéter le libellé en cas de coupure.
                if !part.is_empty() && part.len() + prefix.len() + end + 1 > limit {
                    parts.push(std::mem::take(&mut part));
                }
                part.push_str(&prefix);
                part.push_str(&rest[..end]);
                part.push('\n');
                rest = &rest[end..];
                if rest.is_empty() {
                    break;
                }
            }
            sources.push(super::Source {
                label: label.into(),
                reference: source.clone(),
                text,
            });
        }
        parts.push(part);
        Ok(Self {
            selection: selection.clone(),
            profile: profile.clone(),
            parts,
            sources,
            lang: lang(),
        })
    }

    pub fn profile(&self) -> &Simulation {
        &self.profile
    }

    pub fn parts(&self) -> &[String] {
        &self.parts
    }

    /// Entrée seule, par 1 000 octets UTF-8, arrondie au micro-euro supérieur.
    pub fn estimated_micro_euros(&self) -> u128 {
        let bytes: u128 = self.parts.iter().map(|s| s.len() as u128).sum();
        (bytes * u128::from(self.profile.micro_euros_per_kb)).div_ceil(1000)
    }

    pub fn refuse(self) {}

    /// Relire les données durables, même si les identifiants choisis sont inchangés.
    /// Un découpage proposé exige de sélectionner le lot voulu et de le prévisualiser.
    pub fn confirm(
        self,
        store: &Store,
        selection: &Selection,
        profile: &Simulation,
        transport: &dyn Transport,
    ) -> Result<Vec<RawItem>, GenerationError> {
        generate(transport, &self.authorize(store, selection, profile)?)
    }

    pub(crate) fn authorize(
        self,
        store: &Store,
        selection: &Selection,
        profile: &Simulation,
    ) -> Result<SynthesisRequest, GenerationError> {
        if self.selection != *selection || self.profile != *profile {
            return Err(GenerationError::PreviewExpired);
        }
        if self.parts.len() != 1 {
            return Err(GenerationError::SplitRequired);
        }
        match Self::prepare(store, selection, profile) {
            Ok(current) if current == self => (),
            Err(GenerationError::Storage) => return Err(GenerationError::Storage),
            _ => return Err(GenerationError::PreviewExpired),
        }
        let reserve_micro_euros = self.estimated_micro_euros();
        let request = SynthesisRequest {
            progress: Default::default(),
            sources: self.sources,
            reserve_micro_euros,
            destination: self.profile.destination,
            model: self.profile.model,
            body: self.parts.into_iter().next().unwrap(),
        };
        Ok(request)
    }
}
