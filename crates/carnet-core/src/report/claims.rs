//! Les affirmations restent distinctes par nature et par source. Une divergence
//! invite à comparer les passages. Elle ne tranche jamais à la place du lecteur.
use crate::{RevisionNumber, Segment, SegmentId, Stability};
use crate::{t, tf};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Nature {
    /// Note de la personne, rapprochée des passages qui en parlent.
    Note,
    Point,
    Decision,
    Action,
    Question,
    Comparison,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Citation {
    pub start_ms: u64,
    pub segment: SegmentId,
    pub revision: RevisionNumber,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub nature: Nature,
    pub text: String,
    pub evidence: Vec<Citation>,
    pub owner: Option<String>,
    pub due: Option<String>,
    pub divergence: bool,
}

impl Claim {
    /// Un champ n'est proposé que s'il figure aussi dans le passage cité.
    /// Ne pas déduire une identité d'une piste, d'un prénom isolé ou de « je ».
    pub fn from_sources(
        nature: Nature,
        text: &str,
        mut sources: Vec<(Citation, &str)>,
    ) -> Option<Self> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text.is_empty() || sources.is_empty() {
            return None;
        }
        sources.sort_by(|a, b| a.0.cmp(&b.0));
        let (owner, due) = if nature == Nature::Action {
            action_fields(&text, &sources)
        } else {
            (None, None)
        };
        let mut evidence = sources.into_iter().map(|(c, _)| c).collect::<Vec<_>>();
        evidence.dedup();
        Some(Self {
            nature,
            text,
            evidence,
            owner,
            due,
            divergence: false,
        })
    }
}

/// Verbe qui confie une tâche. `true` en français, `false` en anglais.
fn duty(verb: &str) -> Option<bool> {
    match verb {
        "doit" | "préparera" | "enverra" | "relancera" => Some(true),
        "will" | "must" => Some(false),
        _ => None,
    }
}

/// Même jour dit en français ou en anglais.
fn due_day(word: &str) -> Option<usize> {
    const DAYS: [(&str, &str); 9] = [
        ("lundi", "Monday"),
        ("mardi", "Tuesday"),
        ("mercredi", "Wednesday"),
        ("jeudi", "Thursday"),
        ("vendredi", "Friday"),
        ("samedi", "Saturday"),
        ("dimanche", "Sunday"),
        ("demain", "tomorrow"),
        ("today", "today"),
    ];
    DAYS.iter().position(|(fr, en)| word == *fr || word == *en)
}

fn action_fields(text: &str, sources: &[(Citation, &str)]) -> (Option<String>, Option<String>) {
    let words = |s: &str| {
        s.split(|c: char| !c.is_alphanumeric() && !matches!(c, '-' | '/'))
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    let tokens = words(text);
    // Une date niée, une alternative ou une attribution incertaine exige une relecture.
    let uncertain = |s: &str| {
        s.contains('?')
            || words(s).iter().any(|w| {
                matches!(
                    w.to_lowercase().as_str(),
                    "pas"
                        | "jamais"
                        | "sans"
                        | "peut-être"
                        | "ou"
                        | "not"
                        | "never"
                        | "or"
                        | "maybe"
                        | "perhaps"
                        | "without"
                        | "don"
                        | "doesn"
                        | "won"
                )
            })
    };
    if uncertain(text) || sources.iter().any(|(_, s)| uncertain(s)) {
        return (None, None);
    }

    let originals = sources.iter().map(|(_, s)| words(s)).collect::<Vec<_>>();
    let mut owners = BTreeSet::new();
    let mut dates = BTreeSet::new();
    for pair in tokens.windows(2) {
        let who = &pair[0];
        if duty(&pair[1]).is_some()
            && who.chars().next().is_some_and(char::is_uppercase)
            && !matches!(
                who.as_str(),
                "Il" | "Elle"
                    | "On"
                    | "Je"
                    | "Qui"
                    | "He"
                    | "She"
                    | "I"
                    | "We"
                    | "They"
                    | "You"
                    | "It"
                    | "Who"
                    | "This"
                    | "That"
                    | "There"
            )
            && originals.iter().any(|s| {
                s.windows(2).any(|p| {
                    p[0] == *who
                        && (p[1] == pair[1]
                            // Réponse rédigée dans l'autre langue que la réunion.
                            || duty(&p[1]).is_some_and(|fr| Some(fr) != duty(&pair[1])))
                })
            })
        {
            owners.insert(who.clone());
        }
    }
    for word in &tokens {
        let parts: Vec<_> = word.split(['/', '-']).collect();
        let numeric = parts.len() == 3
            && parts
                .iter()
                .all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        let date = due_day(word);
        if (numeric || date.is_some())
            && originals
                .iter()
                .flatten()
                .any(|s| s == word || date.is_some() && due_day(s) == date)
        {
            dates.insert(word.clone());
        }
    }
    let unique = |set: BTreeSet<String>| {
        if set.len() == 1 {
            set.into_iter().next()
        } else {
            None
        }
    };
    (unique(owners), unique(dates))
}

/// Indices lexicaux français et anglais. Une inversion sur le même sujet
/// signale les deux versions sans effacer la chronologie.
fn stance(text: &str) -> Option<(Vec<String>, bool)> {
    let mut negative = false;
    let mut verb = None;
    let mut topic = Vec::new();
    for w in text.to_lowercase().split(|c: char| !c.is_alphanumeric()) {
        match w {
            "pas" | "jamais" | "plus" | "not" | "never" | "no" | "don" | "doesn" | "didn"
            | "won" => negative = true,
            "maintien" | "conservation" | "garde" | "garder" | "conserve" | "conserver"
            | "maintient" | "maintenir" | "adopte" | "valide" | "accepte" | "active" | "keep"
            | "keeping" | "retain" | "accept" | "adopt" | "approve" | "enable" => {
                topic.clear();
                verb = Some(true)
            }
            "abandon" | "abandonne" | "abandonner" | "retire" | "retirer" | "supprime"
            | "supprimer" | "rejette" | "refuse" | "annule" | "désactive" | "drop" | "dropping"
            | "remove" | "removing" | "cancel" | "reject" | "disable" => {
                topic.clear();
                verb = Some(false)
            }
            "on" | "nous" | "les" | "des" | "une" | "finalement" | "décide" | "décidé" | "est"
            | "the" | "will" | "finally" | "do" | "we" | "decided" | "are" | "have" => (),
            _ if w.chars().count() > 2 || w.chars().any(|c| c.is_ascii_digit()) => {
                topic.push(w.to_owned())
            }
            _ => (),
        }
    }
    topic.sort();
    (!topic.is_empty()).then_some((topic, verb? ^ negative))
}

/// Le moteur peut résumer un revirement en ne citant que le dernier choix.
/// Signaler séparément un passage opposé sur le même sujet. Il ne devient
/// ni une preuve du choix final, ni une nouvelle décision attribuée au groupe.
pub fn compare_sources(points: &mut Vec<Claim>, sources: &[Segment]) {
    let mut candidates: BTreeMap<_, Vec<&Segment>> = BTreeMap::new();
    for s in sources.iter().filter(|s| s.stability == Stability::Final) {
        if s.text.len() > 1024 || s.text.contains('?') {
            continue;
        }
        let lower = s.text.to_lowercase();
        let words: Vec<_> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        if !words
            .iter()
            .any(|w| matches!(*w, "on" | "nous" | "we" | "décidé" | "décide" | "decided"))
            || words.iter().any(|w| {
                matches!(
                    *w,
                    "si" | "pourrait"
                        | "propose"
                        | "peut"
                        | "if"
                        | "might"
                        | "could"
                        | "should"
                        | "maybe"
                )
            })
        {
            continue;
        }
        if let Some(key) = stance(&s.text) {
            candidates.entry(key).or_default().push(s);
        }
    }
    let mut cited: BTreeSet<_> = points
        .iter()
        .filter(|p| p.nature == Nature::Decision)
        .flat_map(|p| p.evidence.iter().map(|e| e.segment.clone()))
        .collect();
    let mut additional = Vec::new();
    for p in points.iter_mut().filter(|p| p.nature == Nature::Decision) {
        let Some((topic, positive)) = stance(&p.text) else {
            continue;
        };
        let Some(own) = candidates.get(&(topic.clone(), positive)) else {
            continue;
        };
        if !own.iter().any(|s| {
            p.evidence
                .iter()
                .any(|c| c.segment == s.id && c.revision == s.revision)
        }) {
            continue;
        }
        let Some(opposite) = candidates.get(&(topic, !positive)) else {
            continue;
        };
        p.divergence = true;
        for s in opposite {
            if cited.insert(s.id.clone()) {
                additional.push(Claim {
                    nature: Nature::Comparison,
                    text: tf!(
                        "Position possiblement contraire à « {} »",
                        "Possibly contradicts “{}”",
                        p.text
                    ),
                    owner: None,
                    due: None,
                    divergence: false,
                    evidence: vec![Citation {
                        segment: s.id.clone(),
                        revision: s.revision,
                        start_ms: s.start_ms,
                    }],
                });
            }
        }
    }
    points.extend(additional);
}

pub fn timestamp(ms: u64) -> String {
    format!("{:02}:{:02}", ms / 60_000, (ms / 1000) % 60)
}

#[derive(Debug)]
pub struct Link {
    /// Positions UTF-8 dans le bloc privé de cette génération.
    pub range: Range<usize>,
    pub evidence: Vec<Citation>,
}

#[derive(Debug)]
pub struct Document {
    pub text: String,
    pub links: Vec<Link>,
}

/// `stamps` écrit l'heure des passages cités sous chaque point. Les liens vers les sources
/// sont gardés à part dans tous les cas.
pub fn compose(summary: &str, mut points: Vec<Claim>, stamps: bool) -> Document {
    let mut seen = BTreeSet::new();
    points.retain(|p| {
        !p.evidence.is_empty()
            && seen.insert((
                p.nature,
                p.text.clone(),
                p.evidence.clone(),
                p.owner.clone(),
                p.due.clone(),
            ))
    });
    points.sort_by_key(|p| (p.nature, p.evidence[0].start_ms));
    let mut positions = BTreeMap::new();
    for point in points.iter().filter(|p| p.nature == Nature::Decision) {
        if let Some((topic, positive)) = stance(&point.text) {
            let group = positions.entry(topic).or_insert((false, false));
            if positive {
                group.0 = true;
            } else {
                group.1 = true;
            }
        }
    }
    let mut out = format!("{}\n\n", super::heading());
    if !summary.trim().is_empty() {
        out.push_str(summary.trim());
        out.push_str(if stamps {
            t!("\n\n_Résumé automatique à vérifier. Les sources ci-dessous concernent les points détaillés._\n\n", "\n\n_Automatic summary, please check it. The sources below refer to the detailed points._\n\n")
        } else {
            t!("\n\n_Résumé automatique à vérifier._\n\n", "\n\n_Automatic summary, please check it._\n\n")
        });
    } else if points.is_empty() {
        out.push_str(t!(
            "Aucun point vérifiable relevé.\n\n",
            "No verifiable points found.\n\n"
        ));
    }
    let mut links = Vec::new();
    let mut previous = None;
    for mut point in points {
        if previous != Some(point.nature) {
            previous = Some(point.nature);
            let title = match point.nature {
                Nature::Note => t!("Vos notes dans la réunion", "Your notes in the meeting"),
                Nature::Point => t!("Points importants", "Key points"),
                Nature::Decision => t!("Décisions", "Decisions"),
                Nature::Action => "Actions",
                Nature::Question => t!("Questions ouvertes", "Open questions"),
                Nature::Comparison => t!("Passages à comparer", "Passages to compare"),
            };
            out.push_str(&format!("### {title}\n\n"));
        }
        if point.nature == Nature::Decision
            && let Some((topic, _)) = stance(&point.text)
        {
            point.divergence |= positions.get(&topic) == Some(&(true, true));
        }
        out.push_str("- ");
        let start = out.len();
        out.push_str(&point.text);
        if point.divergence {
            out.push_str(t!(
                "\n  ⚠ Décisions divergentes à comparer",
                "\n  ⚠ Conflicting decisions, please compare"
            ));
        }
        if point.nature == Nature::Action {
            out.push_str(&tf!(
                "\n  Responsable · {} · Échéance · {} · À confirmer",
                "\n  Owner · {} · Due · {} · To confirm",
                point
                    .owner
                    .as_deref()
                    .unwrap_or(t!("non précisé", "not specified")),
                point
                    .due
                    .as_deref()
                    .unwrap_or(t!("non précisée", "not specified"))
            ));
        }
        let end = out.len();
        if stamps {
            let times = point
                .evidence
                .iter()
                .map(|c| timestamp(c.start_ms))
                .collect::<Vec<_>>();
            out.push_str(&tf!(
                "\n  Verbatim · {}",
                "\n  Transcript · {}",
                times.join(" · ")
            ));
        }
        out.push_str("\n\n");
        links.push(Link {
            range: start..end,
            evidence: point.evidence,
        });
    }
    out.push_str(super::footer());
    out.push('\n');
    Document { text: out, links }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Track;

    fn segment(n: u64, text: &str) -> Segment {
        Segment {
            id: SegmentId::new(n.to_string()).unwrap(),
            revision: RevisionNumber::FIRST,
            start_ms: n * 1000,
            text: text.into(),
            stability: Stability::Final,
            track: Track::Output,
        }
    }

    fn claim(s: &Segment, nature: Nature, text: &str) -> Claim {
        Claim::from_sources(
            nature,
            text,
            vec![(
                Citation {
                    start_ms: s.start_ms,
                    segment: s.id.clone(),
                    revision: s.revision,
                },
                s.text.as_str(),
            )],
        )
        .unwrap()
    }

    #[test]
    fn choix_omis_par_le_modele_et_hypotheses() {
        let sources = [
            segment(
                1,
                "Pour le service on décide de conserver l’API historique.",
            ),
            segment(2, "Finalement on abandonne l’API historique."),
            segment(3, "On pourrait garder l’API historique."),
            segment(4, "On garde l’API de test."),
            segment(5, "On garde l’API historique ?"),
        ];
        let mut points = vec![claim(
            &sources[1],
            Nature::Decision,
            "Abandon de l’API historique",
        )];
        compare_sources(&mut points, &sources);
        assert!(points[0].divergence);
        assert_eq!(points.len(), 2);
        assert_eq!(points[1].nature, Nature::Comparison);
        assert_eq!(points[1].evidence[0].segment, sources[0].id);
    }

    #[test]
    fn negation_decision_et_action_sur_le_meme_sujet() {
        let first = segment(1, "On garde ce format PDF.");
        let last = segment(2, "On ne garde pas ce format PDF.");
        let doc = compose(
            "",
            vec![
                claim(&last, Nature::Decision, &last.text),
                claim(&first, Nature::Action, &first.text),
                claim(&first, Nature::Decision, &first.text),
            ],
            false,
        );
        assert_eq!(doc.links.len(), 3);
        assert!(!doc.text.contains("Verbatim"));
        assert_eq!(doc.text.matches("Décisions divergentes").count(), 2);
        assert_eq!(doc.links[0].evidence[0].segment, first.id);
        assert_eq!(doc.links[1].evidence[0].segment, last.id);
    }

    #[test]
    fn aucune_attribution_sur_voix_ambigue_date_niee_ou_nom_invente() {
        for source in [
            "Je vais prévenir les clients.",
            "Alice doit les prévenir, mais pas vendredi.",
            "On doit prévenir les clients.",
        ] {
            let item = claim(
                &segment(1, source),
                Nature::Action,
                "Alice doit les prévenir vendredi.",
            );
            assert_eq!((item.owner, item.due), (None, None));
        }
    }

    #[test]
    fn responsable_et_echeance_verifies_d_une_langue_a_l_autre() {
        let cite = || Citation {
            segment: SegmentId::new("S1").unwrap(),
            revision: RevisionNumber::FIRST,
            start_ms: 0,
        };
        let fields = |text: &str, source: &str| action_fields(text, &[(cite(), source)]);
        let found = |who: &str, day: &str| (Some(who.to_owned()), Some(day.to_owned()));
        assert_eq!(
            fields(
                "Alice must tell the clients on Friday.",
                "Alice doit prévenir les clients vendredi."
            ),
            found("Alice", "Friday")
        );
        assert_eq!(
            fields(
                "Alice doit prévenir les clients vendredi.",
                "Alice will tell the clients on Friday."
            ),
            found("Alice", "vendredi")
        );
        // Un autre jour ou une autre personne n'est pas confirmé par la citation.
        assert_eq!(
            fields(
                "Alice must tell the clients on Friday.",
                "Marc doit prévenir les clients lundi."
            ),
            (None, None)
        );
        assert_eq!(
            fields("Alice must call on Friday.", "Alice won't call on Friday."),
            (None, None)
        );
    }

    #[test]
    fn compte_rendu_reconnu_apres_un_changement_de_langue() {
        use crate::lang::{Lang, with};
        let english = with(Lang::En, || compose("Budget approved.", vec![], false).text);
        assert!(english.starts_with("## Meeting summary\n\nBudget approved."));
        let french = compose("Budget validé.", vec![], false).text;
        for report in [english, french] {
            let note = format!("Avant\n{report}Après\n");
            assert_eq!(super::super::without_report(&note), "Avant\nAprès\n");
        }
    }
}
