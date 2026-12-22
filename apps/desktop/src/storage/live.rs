//! L03 · Décisions, actions et questions proposées pendant la réunion, par tranches de verbatim
//! définitif. Calcul sur le poste seulement. Tout passe par la relecture : rien n'entre dans
//! la note sans décision de la personne.
use super::{Store, StoreError};
use crate::inference::{GenerationError, LOCAL_DESTINATION, Preview, Simulation, Transport};
use carnet_core::synthesis::Selection;
use carnet_core::{
    Inspection, Notebook, Proposal, Resolver, Review, SegmentId, SessionId, SourceRef, Stability,
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Assez de matière pour une tranche, en octets de verbatim.
const ENOUGH: usize = 1500;
/// Une discussion lente part quand même au bout de ce temps.
const SLOW_MS: u64 = 120_000;
const MINIMUM: usize = 200;
/// Au plus par tranche : le moteur doit pouvoir répondre avant la suivante.
const MOST: usize = 3000;
/// Passages déjà lus, rejoints pour ne pas couper une phrase entre deux tranches.
const OVERLAP: usize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveStage {
    /// Début de capture : ce qui existe déjà n'est pas relu.
    Start,
    Step,
    /// Fin de capture : tout ce qui reste, même court.
    Last,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveState {
    /// Propositions de la séance qui attendent une décision.
    pub waiting: usize,
    /// Fin de capture : il ne reste rien à lancer.
    pub done: bool,
}

#[derive(Default)]
pub(super) struct Seen {
    /// Antérieurs à cette capture : jamais relus, même en chevauchement.
    before: BTreeSet<SegmentId>,
    read: BTreeSet<SegmentId>,
}

impl Store {
    pub fn live_step(
        &mut self,
        book: &Notebook,
        session: &SessionId,
        stage: LiveStage,
        profile: &Simulation,
        transport: Arc<dyn Transport + Send + Sync>,
    ) -> Result<LiveState, StoreError> {
        let mut done = false;
        if !self.running(session) {
            done = self.live_launch(session, stage, profile, transport)?;
        }
        Ok(LiveState {
            waiting: self.waiting_proposals(book, session)?,
            done,
        })
    }

    /// Rend `true` s'il ne reste rien à lire.
    fn live_launch(
        &mut self,
        session: &SessionId,
        stage: LiveStage,
        profile: &Simulation,
        transport: Arc<dyn Transport + Send + Sync>,
    ) -> Result<bool, StoreError> {
        if profile.destination != LOCAL_DESTINATION {
            return Err(StoreError::Corrupt(
                "propositions en direct, voie locale seulement".into(),
            ));
        }
        let mut finals: Vec<_> = self.timeline(session)?;
        finals.retain(|p| {
            p.segment.stability == Stability::Final && !p.segment.text.trim().is_empty()
        });
        let known = self.live.contains_key(session);
        let seen = self.live.entry(session.clone()).or_default();
        if stage == LiveStage::Start || !known {
            seen.before
                .extend(finals.iter().map(|p| p.segment.id.clone()));
            return Ok(stage == LiveStage::Last);
        }
        let mut fresh = Vec::new();
        let mut size = 0;
        for (i, p) in finals.iter().enumerate() {
            if seen.before.contains(&p.segment.id) || seen.read.contains(&p.segment.id) {
                continue;
            }
            if size > 0 && size + p.segment.text.len() > MOST {
                break;
            }
            size += p.segment.text.len();
            fresh.push(i);
        }
        let (Some(&first), Some(&last)) = (fresh.first(), fresh.last()) else {
            return Ok(true);
        };
        let span = finals[last]
            .segment
            .start_ms
            .saturating_sub(finals[first].segment.start_ms);
        if stage != LiveStage::Last && size < ENOUGH && (size < MINIMUM || span < SLOW_MS) {
            return Ok(false);
        }
        let mut selection = Selection::new(session.clone(), false);
        let before = (first.saturating_sub(OVERLAP)..first)
            .filter(|&i| seen.read.contains(&finals[i].segment.id));
        for (n, i) in before.chain(fresh.iter().copied()).enumerate() {
            let segment = &finals[i].segment;
            selection
                .add(
                    format!("P{:05}", n + 1),
                    SourceRef::Segment {
                        segment: segment.id.clone(),
                        revision: segment.revision,
                    },
                )
                .map_err(|e| StoreError::Corrupt(format!("{e:?}")))?;
        }
        // Lue une seule fois, même en échec : le compte rendu couvre toute la réunion.
        seen.read
            .extend(fresh.iter().map(|&i| finals[i].segment.id.clone()));
        let launched = Preview::prepare(self, &selection, profile)
            .and_then(|preview| self.start_live(preview, &selection, profile, transport));
        match launched {
            Ok(()) => crate::log::info(
                "direct.tranche",
                &[("passages", fresh.len().into()), ("octets", size.into())],
            ),
            Err(GenerationError::Storage) => {
                return Err(StoreError::Corrupt("tranche non enregistrée".into()));
            }
            Err(_) => crate::log::warn("direct.tranche_refusee", &[]),
        }
        Ok(false)
    }

    fn waiting_proposals(&self, book: &Notebook, session: &SessionId) -> Result<usize, StoreError> {
        Ok(self
            .standing(book, session)?
            .iter()
            .filter(|p| p.review() == Review::Pending)
            .count())
    }

    /// Propositions dont la preuve tient encore, décidées ou non.
    pub(super) fn standing(
        &self,
        book: &Notebook,
        session: &SessionId,
    ) -> Result<Vec<Proposal>, StoreError> {
        let transcript = self.load_transcript(session)?;
        let resolver = Resolver::new(book, [&transcript]);
        Ok(self
            .load_proposals(session)?
            .into_iter()
            .filter(|p| {
                matches!(resolver.inspect(p.clone()),
                    Inspection::Visible { proofs, .. } if proofs.iter().all(|p| p.changed.is_none()))
            })
            .collect())
    }
}

fn words(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Même proposition, redite d'une tranche à l'autre. Un chiffre ou une négation qui change
/// fait une autre proposition : en cas de doute, montrer les deux.
pub(super) fn repeats(new: &Proposal, old: &Proposal) -> bool {
    if std::mem::discriminant(new.kind()) != std::mem::discriminant(old.kind()) {
        return false;
    }
    let (a, b) = (words(new.text()), words(old.text()));
    let decisive = |w: &String| {
        w.chars().any(|c| c.is_ascii_digit())
            || matches!(
                w.as_str(),
                "ne" | "n"
                    | "pas"
                    | "plus"
                    | "jamais"
                    | "non"
                    | "sans"
                    | "aucun"
                    | "aucune"
                    | "not"
                    | "t"
                    | "no"
                    | "never"
                    | "without"
                    | "none"
            )
    };
    if a.symmetric_difference(&b).any(decisive) {
        return false;
    }
    let common = a.intersection(&b).count();
    let all = a.union(&b).count().max(1);
    let shared = new
        .evidence()
        .iter()
        .any(|e| old.evidence().iter().any(|o| o.source == e.source));
    // Une même phrase citée suffit à rapprocher deux formulations voisines.
    common * 100 >= all * if shared { 50 } else { 80 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carnet_core::{Evidence, Kind, ProposalId, RevisionNumber};

    fn decision(text: &str, segment: &str) -> Proposal {
        Proposal::new(
            ProposalId::new("p").unwrap(),
            SessionId::new("s").unwrap(),
            Kind::Decision,
            text,
            vec![Evidence {
                source: SourceRef::Segment {
                    segment: SegmentId::new(segment).unwrap(),
                    revision: RevisionNumber::FIRST,
                },
                quote: "x".into(),
            }],
        )
        .unwrap()
    }

    #[test]
    fn redites_rapprochees_sans_confondre_chiffres_ni_negations() {
        let old = decision("Garder le format JSON pour l'export", "a");
        assert!(repeats(
            &decision("Garder le format JSON pour l’export.", "b"),
            &old
        ));
        assert!(repeats(&decision("Garder le format JSON", "a"), &old));
        assert!(!repeats(&decision("Garder le format JSON", "b"), &old));
        assert!(!repeats(
            &decision("Ne pas garder le format JSON pour l'export", "a"),
            &old
        ));
        let v2 = decision("Livrer la version 2 lundi", "a");
        assert!(!repeats(&decision("Livrer la version 3 lundi", "a"), &v2));
    }
}
