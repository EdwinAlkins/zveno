//! Brouillon affiché par l'éditeur et état de sa sauvegarde.
//!
//! Un accusé fait seulement progresser l'état. Il ne remplace jamais le texte du champ.

use crate::note::RevisionNumber;

/// Numéro local d'une modification, croissant pour un même brouillon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EditSeq(u64);

impl EditSeq {
    pub fn get(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveStatus {
    /// Le texte affiché est celui de la dernière révision durable.
    Saved(RevisionNumber),
    /// Le texte affiché diffère de ce qui est confirmé, ou rien n'est encore confirmé.
    Modified,
    /// La dernière écriture a échoué et aucune écriture plus récente n'a réussi.
    Failed(String),
}

#[derive(Default)]
pub struct Draft {
    text: String,
    edit: u64,
    saved: u64,
    revision: Option<RevisionNumber>,
    failure: Option<(u64, String)>,
}

impl Draft {
    /// Reprend un texte déjà durable, par exemple à la réouverture.
    pub fn restored(text: impl Into<String>, revision: RevisionNumber) -> Self {
        Self {
            text: text.into(),
            revision: Some(revision),
            ..Self::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn edit(&mut self, text: impl Into<String>) -> EditSeq {
        self.text = text.into();
        self.edit += 1;
        EditSeq(self.edit)
    }

    /// Numéro et texte à soumettre, si le texte affiché n'est pas encore confirmé.
    pub fn pending(&self) -> Option<(EditSeq, &str)> {
        (self.edit > self.saved).then_some((EditSeq(self.edit), self.text.as_str()))
    }

    /// Un accusé égal ou antérieur au dernier succès est ignoré.
    pub fn acknowledge(&mut self, seq: EditSeq, result: Result<RevisionNumber, String>) {
        if seq.0 <= self.saved || seq.0 > self.edit {
            return;
        }
        match result {
            Ok(revision) => {
                self.saved = seq.0;
                self.revision = Some(revision);
                if self.failure.as_ref().is_some_and(|(at, _)| *at <= seq.0) {
                    self.failure = None;
                }
            }
            Err(message) => {
                if self.failure.as_ref().is_none_or(|(at, _)| *at <= seq.0) {
                    self.failure = Some((seq.0, message));
                }
            }
        }
    }

    pub fn status(&self) -> SaveStatus {
        if let Some((_, message)) = &self.failure {
            return SaveStatus::Failed(message.clone());
        }
        match self.revision {
            Some(revision) if self.edit == self.saved => SaveStatus::Saved(revision),
            _ => SaveStatus::Modified,
        }
    }
}
