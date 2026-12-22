//! Validation d'une réponse de synthèse déjà décodée (ADR 005).
//!
//! Le texte reçu est une donnée sans pouvoir d'action. Les refus portent sur la structure :
//! type, bornes, appartenance à la sélection, révision, extrait, engagements sans preuve.
//! Les indices de contresens sont signalés à part pour la relecture humaine : une réponse
//! valide n'est pas pour autant juste.

use std::collections::BTreeMap;

use crate::note::SessionId;
use crate::proposal::{
    Evidence, EvidenceError, Kind, Proposal, ProposalId, Resolved, Resolver, SourceRef,
};
use crate::transcript::Track;

pub const MAX_ITEMS: usize = 50;
pub const MAX_EVIDENCE: usize = 8;
pub const MAX_TEXT_CHARS: usize = 500;
pub const MAX_QUOTE_CHARS: usize = 600;
pub const MAX_FIELD_CHARS: usize = 100;

/// Preuve telle que reçue : libellé de la sélection, révision et extrait.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEvidence {
    pub source: String,
    pub revision: u64,
    pub quote: String,
}

/// Proposition telle que reçue, avant toute vérification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawItem {
    pub kind: String,
    pub text: String,
    pub evidence: Vec<RawEvidence>,
    pub owner: Option<String>,
    pub due: Option<String>,
}

/// Instantané des sources envoyées, sous les libellés montrés au fournisseur.
#[derive(Clone, PartialEq, Eq)]
pub struct Selection {
    session: SessionId,
    personal_microphone: bool,
    entries: BTreeMap<String, SourceRef>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum SelectionError {
    DuplicateLabel(String),
    EmptyLabel,
}

impl Selection {
    /// `personal_microphone` : la personne a confirmé que la piste micro est sa propre voix.
    pub fn new(session: SessionId, personal_microphone: bool) -> Self {
        Self {
            session,
            personal_microphone,
            entries: BTreeMap::new(),
        }
    }

    pub fn add(
        &mut self,
        label: impl Into<String>,
        source: SourceRef,
    ) -> Result<(), SelectionError> {
        let label = label.into();
        if label.trim().is_empty() {
            return Err(SelectionError::EmptyLabel);
        }
        if self.entries.contains_key(&label) {
            return Err(SelectionError::DuplicateLabel(label));
        }
        self.entries.insert(label, source);
        Ok(())
    }

    pub fn session(&self) -> &SessionId {
        &self.session
    }

    pub fn entries(&self) -> impl Iterator<Item = (&str, &SourceRef)> {
        self.entries
            .iter()
            .map(|(label, source)| (label.as_str(), source))
    }

    /// Texte exact à transmettre : une ligne par source, sous son libellé et sa révision.
    /// Une source privée, provisoire ou étrangère fait échouer la préparation.
    pub fn request_body(&self, resolver: &Resolver<'_>) -> Result<String, (String, EvidenceError)> {
        let mut body = String::new();
        for (label, source) in &self.entries {
            let resolved = resolver
                .locate(&self.session, source)
                .map_err(|err| (label.clone(), err))?;
            let revision = match source {
                SourceRef::Block { revision, .. } | SourceRef::Segment { revision, .. } => revision,
            };
            body.push_str(&format!(
                "[{label} v{}] {}\n",
                revision.get(),
                resolved.text()
            ));
        }
        Ok(body)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResponseError {
    TooManyItems(usize),
}

/// Raison d'un refus structurel, pour une proposition donnée.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    UnknownKind(String),
    EmptyText,
    TooLong(&'static str),
    NoEvidence,
    TooMuchEvidence(usize),
    /// Libellé absent de la sélection envoyée.
    NotSelected(String),
    /// Révision différente de celle de la sélection.
    RevisionMismatch {
        source: String,
        selected: u64,
    },
    Evidence {
        source: String,
        error: EvidenceError,
    },
    /// Responsable ou échéance pour une décision ou une question.
    FieldNotAllowed(&'static str),
    /// Responsable introuvable dans les preuves, ou « moi » sans micro personnel confirmé.
    UnsupportedOwner(String),
    /// Échéance absente des extraits cités.
    UnsupportedDue(String),
}

/// Indice de contresens à montrer en relecture. Heuristique en français et en anglais, faux positifs possibles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    /// Décision ou action appuyée sur une formulation hypothétique (« on pourrait »…).
    TentativeSource,
    /// Décision affirmative appuyée sur une phrase négative (« on ne fixe pas »…).
    NegatedSource,
}

#[derive(Debug)]
pub struct Validated {
    pub proposal: Proposal,
    pub flags: Vec<Flag>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub valid: Vec<Validated>,
    /// Position dans la réponse et raison du refus.
    pub refused: Vec<(usize, Refusal)>,
}

const TENTATIVE: &[&str] = &[
    "pourrait",
    "pourrions",
    "pourriez",
    "peut-être",
    "éventuellement",
    "on verra",
    "à voir",
    "si on",
    " could ",
    " might ",
    "maybe",
    "perhaps",
    "we'll see",
    "we’ll see",
    " if we ",
    "?",
];
const NEGATIONS: &[&str] = &[
    " ne ", " n’", " n'", " pas ", " jamais", " aucun", " aucune", " not ", "n't ", "n’t ",
    " never ", " no ",
];

/// Valide chaque proposition indépendamment. Les identifiants suivent `prefix-1`, `prefix-2`…
pub fn validate(
    selection: &Selection,
    resolver: &Resolver<'_>,
    prefix: &str,
    items: Vec<RawItem>,
) -> Result<Report, ResponseError> {
    if items.len() > MAX_ITEMS {
        return Err(ResponseError::TooManyItems(items.len()));
    }
    let mut report = Report::default();
    for (index, item) in items.into_iter().enumerate() {
        match validate_item(
            selection,
            resolver,
            &format!("{prefix}-{}", index + 1),
            item,
        ) {
            Ok(validated) => report.valid.push(validated),
            Err(refusal) => report.refused.push((index, refusal)),
        }
    }
    Ok(report)
}

fn validate_item(
    selection: &Selection,
    resolver: &Resolver<'_>,
    id: &str,
    item: RawItem,
) -> Result<Validated, Refusal> {
    let RawItem {
        kind,
        text,
        evidence,
        owner,
        due,
    } = item;
    if text.trim().is_empty() {
        return Err(Refusal::EmptyText);
    }
    check_len(&text, MAX_TEXT_CHARS, "texte")?;
    for field in owner.iter().chain(due.iter()) {
        check_len(field, MAX_FIELD_CHARS, "champ")?;
    }
    let kind = match kind.as_str() {
        "decision" | "question_ouverte" if owner.is_some() => {
            return Err(Refusal::FieldNotAllowed("responsable"));
        }
        "decision" | "question_ouverte" if due.is_some() => {
            return Err(Refusal::FieldNotAllowed("echeance"));
        }
        "decision" => Kind::Decision,
        "question_ouverte" => Kind::OpenQuestion,
        "action" => Kind::Action {
            owner: owner.clone(),
            due: due.clone(),
        },
        _ => return Err(Refusal::UnknownKind(kind)),
    };
    if evidence.is_empty() {
        return Err(Refusal::NoEvidence);
    }
    if evidence.len() > MAX_EVIDENCE {
        return Err(Refusal::TooMuchEvidence(evidence.len()));
    }

    let mut checked = Vec::with_capacity(evidence.len());
    let mut resolved = Vec::with_capacity(evidence.len());
    for raw in evidence {
        check_len(&raw.quote, MAX_QUOTE_CHARS, "extrait")?;
        let source = selection
            .entries
            .get(&raw.source)
            .ok_or_else(|| Refusal::NotSelected(raw.source.clone()))?;
        let selected = match source {
            SourceRef::Block { revision, .. } | SourceRef::Segment { revision, .. } => *revision,
        };
        if selected.get() != raw.revision {
            return Err(Refusal::RevisionMismatch {
                source: raw.source,
                selected: selected.get(),
            });
        }
        let evidence = Evidence {
            source: source.clone(),
            quote: raw.quote,
        };
        let found = resolver
            .resolve(&selection.session, &evidence)
            .map_err(|error| Refusal::Evidence {
                source: raw.source.clone(),
                error,
            })?;
        resolved.push(found);
        checked.push(evidence);
    }

    let quotes: Vec<&str> = checked.iter().map(|e| e.quote.as_str()).collect();
    if let Some(owner) = &owner {
        let me =
            owner.trim().eq_ignore_ascii_case("moi") || owner.trim().eq_ignore_ascii_case("me");
        let supported = if me {
            selection.personal_microphone
                && resolved
                    .iter()
                    .any(|r| matches!(r, Resolved::Segment(s) if s.track == Track::Microphone))
        } else {
            quotes.iter().any(|q| contains_ci(q, owner))
        };
        if !supported {
            return Err(Refusal::UnsupportedOwner(owner.clone()));
        }
    }
    if let Some(due) = &due
        && !quotes.iter().any(|q| contains_ci(q, due))
    {
        return Err(Refusal::UnsupportedDue(due.clone()));
    }

    let proposal = Proposal::new(
        ProposalId::new(id).map_err(|_| Refusal::EmptyText)?,
        selection.session.clone(),
        kind,
        text,
        checked,
    )
    .map_err(|_| Refusal::NoEvidence)?;
    let flags = warnings(&proposal);
    Ok(Validated { proposal, flags })
}

/// Recalculer les avertissements à la réouverture, sans dupliquer les extraits.
pub fn warnings(proposal: &Proposal) -> Vec<Flag> {
    let kind = proposal.kind();
    let text = proposal.text();
    let quotes: Vec<_> = proposal
        .evidence()
        .iter()
        .map(|e| e.quote.as_str())
        .collect();
    let mut flags = Vec::new();
    let affirmative = matches!(kind, Kind::Decision | Kind::Action { .. });
    if affirmative && quotes.iter().any(|q| has_any(q, TENTATIVE)) {
        flags.push(Flag::TentativeSource);
    }
    if matches!(kind, Kind::Decision)
        && quotes.iter().any(|q| has_any(q, NEGATIONS))
        && !has_any(text, NEGATIONS)
    {
        flags.push(Flag::NegatedSource);
    }

    flags
}

fn check_len(value: &str, max: usize, field: &'static str) -> Result<(), Refusal> {
    if value.chars().count() > max {
        return Err(Refusal::TooLong(field));
    }
    Ok(())
}

/// Présence d'un mot ou d'une expression entière, sans tenir compte de la casse.
fn contains_ci(haystack: &str, needle: &str) -> bool {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return false;
    }
    let haystack = haystack.to_lowercase();
    haystack.match_indices(&needle).any(|(start, _)| {
        let before = haystack[..start].chars().next_back();
        let after = haystack[start + needle.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// Recherche entourée d'espaces pour éviter les sous-mots (« pas » dans « passer »).
fn has_any(text: &str, markers: &[&str]) -> bool {
    let padded = format!(" {} ", text.to_lowercase());
    markers.iter().any(|marker| padded.contains(marker))
}
