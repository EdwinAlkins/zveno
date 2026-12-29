//! Compte rendu de fin de réunion écrit dans la note : résumé condensé, points importants,
//! décisions, actions et questions ouvertes. Demande du porteur du 21 décembre 2026.
//!
//! Le moteur lit la réunion par tranches (mode rattrapage : résumé et points cités), puis
//! condense les résumés des tranches en un seul. Les points sont regroupés par type, sans
//! doublon, dans l'ordre de la réunion.
use super::{Assistant, TransportError};

use zveno_application::{Provider, draft};
use zveno_core::{
    Segment,
    report::{Document, compose},
    t,
};

/// Préférence « oui » : heures des passages cités écrites dans la note. Absente : non.
pub const STAMPS_KEY: &str = "heures_sources";

/// `day` est le jour de la réunion, pour dater « demain ».
pub fn write_report(
    assistant: &dyn Assistant,
    notes: &[String],
    passages: &[Segment],
    stamps: bool,
    day: i64,
    progress: &dyn Fn(usize, usize),
) -> Result<Document, TransportError> {
    use zveno_application::DraftError;
    let report = draft(assistant, notes, passages, progress).map_err(|e| match e {
        DraftError::Provider(e) => e,
        DraftError::InvalidPoint => TransportError::InvalidResponse,
    })?;
    let mut doc = compose(&report.summary, report.points, stamps, day);
    signal_missing(&mut doc.text, &report.missing);
    Ok(doc)
}

/// Extraits sans résumé, écrits juste avant la mention finale : les liens déjà posés restent
/// valables.
fn signal_missing(text: &mut String, missing: &[(u64, u64)]) {
    use zveno_core::report::{footer, timestamp};
    if missing.is_empty() {
        return;
    }
    let mut section = String::from(t!(
        "### Passages non résumés\n\nLe modèle n'a pas su les traiter. Relisez-les dans le verbatim.\n\n",
        "### Passages not summarized\n\nThe model could not process them. Read them in the transcript.\n\n"
    ));
    for &(start, end) in missing {
        section.push_str(&format!("- {} – {}\n", timestamp(start), timestamp(end)));
    }
    section.push('\n');
    let at = text.rfind(footer()).unwrap_or(text.len());
    text.insert_str(at, &section);
}

impl Provider for dyn Assistant + '_ {
    type Error = TransportError;
    fn extract(
        &self,
        notes: &[String],
        passages: &[String],
    ) -> Result<zveno_application::CatchUp, Self::Error> {
        self.catch_up_noted(notes, passages)
    }
    fn retry_shorter(error: &Self::Error) -> bool {
        *error == TransportError::InvalidResponse
    }
}

#[cfg(test)]
fn segments(lines: Vec<String>) -> Vec<Segment> {
    lines
        .into_iter()
        .enumerate()
        .map(|(i, text)| Segment {
            id: zveno_core::SegmentId::new(i.to_string()).unwrap(),
            revision: zveno_core::RevisionNumber::FIRST,
            start_ms: i as u64 * 1000,
            track: zveno_core::Track::Output,
            stability: zveno_core::Stability::Final,
            text,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::{Answer, CatchUp, CatchUpPoint};
    use std::sync::Mutex;

    /// Moteur fictif : résume chaque tranche par son premier passage.
    struct Fake {
        calls: Mutex<Vec<usize>>,
    }

    impl Assistant for Fake {
        fn catch_up(&self, passages: &[String]) -> Result<CatchUp, TransportError> {
            self.calls.lock().unwrap().push(passages.len());
            Ok(CatchUp {
                summary: format!("Résumé de « {} ».", passages[0]),
                points: vec![
                    CatchUpPoint {
                        kind: "action".into(),
                        text: "Paul relance le traiteur.".into(),
                        passages: vec![0],
                    },
                    CatchUpPoint {
                        kind: "point".into(),
                        text: format!("Sujet {}", passages.len()),
                        passages: vec![0],
                    },
                ],
            })
        }
        fn ask(&self, _: &str, _: &[String]) -> Result<Answer, TransportError> {
            unreachable!()
        }
        fn place(&self) -> String {
            "cet ordinateur".into()
        }
    }

    #[test]
    fn tranches_condensees_et_points_sans_doublon() {
        let passages: Vec<String> = (0..200).map(|i| format!("Phrase {i}")).collect();
        let fake = Fake {
            calls: Mutex::new(Vec::new()),
        };
        let seen = Mutex::new(Vec::new());
        let report = write_report(
            &fake,
            &[],
            &segments(passages),
            false,
            20_805,
            &|done, total| {
                seen.lock().unwrap().push((done, total));
            },
        )
        .unwrap();
        // Trois tranches de 80, 80 et 40, puis la condensation des trois résumés.
        assert_eq!(*fake.calls.lock().unwrap(), [80, 80, 40, 3]);
        assert_eq!(
            *seen.lock().unwrap(),
            [(0, 4), (1, 4), (2, 4), (3, 4), (4, 4)]
        );
        assert!(
            report
                .text
                .starts_with("## Compte rendu\n\nRésumé de « Résumé de « Phrase 0 ». ».")
        );
        // Un même texte à trois moments distincts reste vérifiable à chaque instant.
        assert_eq!(report.text.matches("Paul relance le traiteur.").count(), 3);
        assert_eq!(report.links.len(), 6);
        for (i, link) in report.links.iter().enumerate() {
            assert_eq!(link.evidence[0].start_ms, (i % 3) as u64 * 80_000);
        }
        assert!(report.text.trim_end().ends_with(zveno_core::report::FOOTER));
    }

    #[test]
    fn passages_refuses_signales_avant_la_mention_finale() {
        let footer = zveno_core::report::FOOTER;
        let mut text = format!("## Compte rendu\n\nRésumé.\n\n{footer}");
        let same = text.clone();
        signal_missing(&mut text, &[]);
        assert_eq!(text, same);
        signal_missing(&mut text, &[(65_000, 130_000)]);
        assert!(text.starts_with("## Compte rendu\n\nRésumé.\n\n### Passages non résumés"));
        assert!(text.contains("- 01:05 – 02:10\n"));
        assert!(text.ends_with(footer));
    }
}

/// Essai réel lancé à la main : `ZVENO_LLAMA=… ZVENO_LLAMA_MODELE=… cargo test --release
/// --lib compte_rendu_reel -- --ignored --nocapture`. Réunion fictive de 160 passages.
#[test]
#[ignore]
fn compte_rendu_reel() {
    let config = super::LocalConfig::from_env().expect("ZVENO_LLAMA et ZVENO_LLAMA_MODELE");
    let engine = super::LocalTransport::new(config);
    let topics = [
        "Bon, on prépare la fête du quartier, qui veut commencer ?",
        "Moi j'ai fini le plan des stands hier soir, il reste à vérifier l'électricité.",
        "La vérification, je propose qu'on la fasse jeudi avec deux bénévoles.",
        "D'accord, on part sur jeudi, Alice s'occupe de prévenir les bénévoles.",
        "Côté matériel, on a toujours la sono qui se coupe quand il pleut.",
        "Je regarde ça aujourd'hui, je pense que c'est la rallonge qui prend l'eau.",
        "Il faudrait aussi relire l'affiche avant demain.",
        "Je m'en charge, je relis et je corrige d'ici demain midi.",
        "On n'a toujours pas de réponse du traiteur, quelqu'un peut le relancer ?",
        "Je le relance cet après-midi par message.",
        "Pour le programme, on le présente à la mairie vendredi.",
        "Est-ce qu'on sait si la scène sera prête pour la fin du mois ?",
        "Pas sûr, Marc doit nous donner l'état exact, on lui demandera.",
        "OK, ça marche, autre chose ?",
        "Non c'est bon pour moi, bonne journée à tous.",
    ];
    let passages: Vec<String> = (0..160)
        .map(|i| {
            let t = topics[(i * 7) % topics.len()];
            if i % 3 == 0 {
                format!("{t} Euh voilà.")
            } else {
                t.to_owned()
            }
        })
        .collect();
    let started = std::time::Instant::now();
    let report = write_report(
        &engine,
        &[],
        &segments(passages),
        false,
        20_805,
        &|done, total| {
            println!(
                "étape {done}/{total} à {:.0} s",
                started.elapsed().as_secs_f64()
            );
        },
    )
    .unwrap();
    println!(
        "--- {:.0} s ---\n{}",
        started.elapsed().as_secs_f64(),
        report.text
    );
}

/// Diagnostic de développement. Les phrases restent fictives et le moteur reste local.
#[test]
#[ignore = "moteur et modèle locaux nécessaires"]
fn decisions_inversees_modele_local() {
    let engine = super::LocalTransport::new(super::LocalConfig::from_env().unwrap());
    let lines = segments(
        [
            "Pour la migration on décide de conserver l’API historique.",
            "On corrige la décision. Finalement on abandonne l’API historique.",
            "Alice doit prévenir les bénévoles vendredi.",
            "La date de bascule reste une question ouverte.",
        ]
        .map(String::from)
        .to_vec(),
    );
    let report = write_report(&engine, &[], &lines, false, 20_805, &|_, _| {}).unwrap();
    println!("{}", report.text);
    for source in &lines {
        assert!(
            report
                .links
                .iter()
                .any(|l| l.evidence.iter().any(|p| p.segment == source.id)),
            "Source absente du rendu {}",
            source.id.as_str()
        );
    }
    assert!(report.text.contains("Décisions divergentes"));
    assert!(report.text.contains(" · Alice ? · 2026-12-25 ?"));
    for link in &report.links {
        assert!(link.evidence.iter().all(|proof| {
            lines
                .iter()
                .any(|s| s.id == proof.segment && s.revision == proof.revision)
        }));
    }
}

/// Essai réel des notes personnelles, sur une réunion fictive, avec et sans elles.
#[test]
#[ignore = "moteur et modèle locaux nécessaires"]
fn notes_personnelles_modele_local() {
    let engine = super::LocalTransport::new(super::LocalConfig::from_env().unwrap());
    let lines = segments(
        [
            "Bonjour à tous, on commence le point hebdomadaire.",
            "La préparation de la salle avance normalement.",
            "Pour le budget, on dépasse de huit mille euros ce trimestre.",
            "Il faudra trouver où réduire, on regardera la semaine prochaine.",
            "Thomas n'a toujours pas rendu la clé de la salle.",
            "Claire le relance jeudi matin.",
            "La démonstration est maintenue au quinze janvier.",
            "Rien d'autre pour moi, bonne journée.",
        ]
        .map(String::from)
        .to_vec(),
    );
    // La dernière note n'a jamais été évoquée : elle ne doit pas entrer dans le compte rendu.
    let notes = [
        "Budget à vérifier",
        "Relancer Thomas",
        "Réserver la salle Neptune",
    ]
    .map(String::from);
    for notes in [&notes[..], &[]] {
        let started = std::time::Instant::now();
        let report = write_report(&engine, notes, &lines, false, 20_805, &|_, _| {}).unwrap();
        println!(
            "--- {} note(s), {:.0} s\n{}",
            notes.len(),
            started.elapsed().as_secs_f64(),
            report.text
        );
        assert!(!report.text.contains("Neptune"));
        assert_eq!(report.text.contains("Vos notes"), !notes.is_empty());
    }
}

/// Essai réel : réunion fictive dont une tranche demande plus que la sortie du moteur.
#[test]
#[ignore = "moteur et modèle locaux nécessaires"]
fn tranche_dense_modele_local() {
    let engine = super::LocalTransport::new(super::LocalConfig::from_env().unwrap());
    let who = ["Paul", "Marie", "Alice", "Marc", "Zoé", "Hugo", "Léa"];
    let topics = [
        "le budget",
        "la salle",
        "le traiteur",
        "la sono",
        "les affiches",
        "le parking",
        "la mairie",
        "les bénévoles",
        "le planning",
        "la billetterie",
    ];
    let lines: Vec<String> = (0..80)
        .map(|i| {
            let (who, topic) = (who[i % 7], topics[i * 3 % 10]);
            let said = match i % 5 {
                0 => format!("doit relancer {topic} avant vendredi"),
                1 => format!("propose de revoir {topic} la semaine prochaine"),
                2 => format!("a terminé le point sur {topic} hier"),
                3 => format!("demande qui s'occupe de {topic}"),
                _ => format!("confirme qu'on garde {topic} comme prévu"),
            };
            format!("{who} {said}, dossier {}.", i + 1)
        })
        .collect();
    let started = std::time::Instant::now();
    let report = write_report(&engine, &[], &segments(lines), false, 20_805, &|_, _| {}).unwrap();
    println!(
        "--- {:.0} s, {} liens\n{}",
        started.elapsed().as_secs_f64(),
        report.links.len(),
        report.text
    );
    assert!(!report.links.is_empty());
}
