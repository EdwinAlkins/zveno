//! Plans de relecture locaux. Un plan ne possède ni le texte des sources ni les décisions.
//! Les positions renvoient à la liste inspectée au même instant.
use crate::t;
use crate::{Block, Inspection, Kind, Review, SourceRef, Visibility, synthesis};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    #[default]
    Technical,
    Individual,
    Free,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub template: Template,
    pub sections: Vec<Section>,
    pub private_count: usize,
    pub withdrawn: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub items: Vec<usize>,
}

impl Plan {
    fn section(&mut self, title: &str) -> &mut Section {
        if let Some(i) = self.sections.iter().position(|s| s.title == title) {
            return &mut self.sections[i];
        }
        self.sections.push(Section {
            title: title.to_owned(),
            items: vec![],
        });
        self.sections.last_mut().unwrap()
    }
}

impl Template {
    pub const ALL: [Self; 3] = [Self::Technical, Self::Individual, Self::Free];
    /// Clé stable pour les préférences du poste.
    pub fn key(self) -> &'static str {
        match self {
            Self::Technical => "technique",
            Self::Individual => "individuel",
            Self::Free => "libre",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }

    /// Nom affiché à l'utilisateur, sans numéro de version.
    pub fn name(self) -> &'static str {
        match self {
            Self::Technical => t!("Technique", "Technical"),
            Self::Individual => t!("Individuel", "One-on-one"),
            Self::Free => t!("Libre", "Free-form"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Technical => t!("Technique v1", "Technical v1"),
            Self::Individual => t!("Individuel v1", "One-on-one v1"),
            Self::Free => t!("Libre v1", "Free-form v1"),
        }
    }

    /// Une annulation exige une référence explicite dans la séance ou un rejet humain.
    /// Un simple changement de gabarit ne valide aucun ajout.
    pub fn propose(self, blocks: &[Block], items: &[Inspection], withdrawn: &[SourceRef]) -> Plan {
        let mut plan = Plan {
            template: self,
            sections: vec![],
            private_count: blocks
                .iter()
                .filter(|b| b.visibility == Visibility::Private)
                .count(),
            withdrawn: 0,
        };
        let titles: &[&str] = match self {
            Self::Technical => &[
                "Options",
                t!("Motivations", "Reasons"),
                t!("Décisions", "Decisions"),
                t!("Risques", "Risks"),
                "Actions",
                "Questions",
            ],
            Self::Individual => &[
                t!("Engagements", "Commitments"),
                t!("Prochain point", "Next check-in"),
            ],
            Self::Free => &[],
        };
        for title in titles {
            plan.section(title);
        }
        if self == Self::Free {
            for line in blocks
                .iter()
                .filter(|b| b.visibility == Visibility::Shareable)
                .flat_map(|b| b.text.lines())
            {
                let line = line.trim();
                let title = line.trim_start_matches('#');
                let n = line.len() - title.len();
                if (1..=6).contains(&n) && title.starts_with(' ') && !title.trim().is_empty() {
                    plan.section(title.trim());
                }
            }
            if plan.sections.is_empty() {
                for name in [
                    t!("Choix", "Choices"),
                    t!("À faire", "To do"),
                    t!("À éclaircir", "To clarify"),
                ] {
                    plan.section(name);
                }
            }
        }
        for (index, item) in items.iter().enumerate() {
            let Inspection::Visible { proposal, .. } = item else {
                plan.section(t!("Preuves indisponibles", "Sources unavailable"))
                    .items
                    .push(index);
                continue;
            };
            if proposal.review() == Review::Rejected
                || proposal
                    .evidence()
                    .iter()
                    .any(|e| withdrawn.contains(&e.source))
            {
                plan.withdrawn += 1;
                continue;
            }
            let flags = synthesis::warnings(proposal);
            // Les rubriques techniques sont attribuées sur une mention explicite dans
            // le texte proposé et la citation. Aucune raison n’est déduite d’une décision.
            // La citation peut être dans l'autre langue que le texte proposé.
            let explicit = |labels: &[&str]| {
                let text = proposal.text().to_lowercase();
                labels.iter().any(|l| text.starts_with(l))
                    && proposal.evidence().iter().any(|e| {
                        let quote = e.quote.to_lowercase();
                        labels.iter().any(|l| quote.contains(l))
                    })
            };
            let section = if item.current().is_none()
                || flags.contains(&synthesis::Flag::NegatedSource)
            {
                t!("À revoir", "To review")
            } else if flags.contains(&synthesis::Flag::TentativeSource) {
                if self == Self::Technical {
                    "Options"
                } else {
                    t!("À confirmer", "To confirm")
                }
            } else {
                match (self, proposal.kind()) {
                    (Self::Technical, _) if explicit(&["risque", "risk"]) => t!("Risques", "Risks"),
                    (Self::Technical, _) if explicit(&["motivation", "reason"]) => {
                        t!("Motivations", "Reasons")
                    }
                    (Self::Technical, _) if explicit(&["option"]) => "Options",
                    (Self::Technical, Kind::Decision) => t!("Décisions", "Decisions"),
                    (Self::Technical, Kind::Action { .. }) => "Actions",
                    (Self::Technical, Kind::OpenQuestion) => "Questions",
                    (Self::Individual, Kind::OpenQuestion) => t!("Prochain point", "Next check-in"),
                    (Self::Individual, _) => t!("Engagements", "Commitments"),
                    (Self::Free, kind) => {
                        let text = proposal.text().to_lowercase();
                        if let Some(s) = plan
                            .sections
                            .iter_mut()
                            .find(|s| text.contains(&s.title.to_lowercase()))
                        {
                            s.items.push(index);
                            continue;
                        }
                        match kind {
                            Kind::Decision => t!("Choix", "Choices"),
                            Kind::Action { .. } => t!("À faire", "To do"),
                            Kind::OpenQuestion => t!("À éclaircir", "To clarify"),
                        }
                    }
                }
            };
            plan.section(section).items.push(index);
        }
        plan
    }
}
