//! Réponse déterministe à partir du cas fictif. Aucun appel réseau.
use carnet_core::Note;
use carnet_core::review::{Citation, Origin, Preview, Source};
use serde_json::Value;

const CASE: &str = include_str!("../../../docs/cas/pdf.json");

fn original_note(input: &Value) -> Note {
    let mut note = Note::default();
    note.replace_text(input["notes"][0]["texte"].as_str().unwrap());
    note
}

fn selection<'a>(input: &'a Value, note: &'a Note) -> Preview<'a> {
    let session = input["session"].as_str().unwrap();
    let n3 = &input["notes"][0];
    let human = Source {
        session,
        id: n3["id"].as_str().unwrap(),
        revision: n3["revision"].as_u64().unwrap(),
        origin: Origin::Note {
            private: n3["prive"].as_bool().unwrap(),
        },
        text: note.text(),
    };
    let segments = input["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|segment| Source {
            session,
            id: segment["id"].as_str().unwrap(),
            revision: segment["revision"].as_u64().unwrap(),
            origin: Origin::FinalSegment {
                start_s: segment["debut_s"].as_u64().unwrap(),
            },
            text: segment["texte"].as_str().unwrap(),
        });
    Preview::from_selection(session, std::iter::once(human).chain(segments)).unwrap()
}

struct Proposal {
    kind: &'static str,
    text: &'static str,
    evidence: Citation<'static>,
    owner: Option<&'static str>,
    date: Option<&'static str>,
}

// Le double ne reçoit ni les attentes du test ni le texte privé.
fn simulated_response(personal_microphone: bool) -> [Proposal; 3] {
    [
        Proposal {
            kind: "decision",
            text: "Conserver le sondage",
            evidence: Citation {
                id: "S45",
                revision: 1,
                quote: "Finalement on garde le sondage.",
            },
            owner: None,
            date: None,
        },
        Proposal {
            kind: "question_ouverte",
            text: "Seuil à déterminer",
            evidence: Citation {
                id: "S45",
                revision: 1,
                quote: "On ne fixe pas de seuil aujourd’hui.",
            },
            owner: None,
            date: None,
        },
        Proposal {
            kind: "action",
            text: "Préparer un jeu d’un million de lignes",
            evidence: Citation {
                id: "S46",
                revision: 1,
                quote: "Je prépare un jeu d’un million de lignes.",
            },
            owner: personal_microphone.then_some("moi"),
            date: None,
        },
    ]
}

fn main() {
    let input: Value = serde_json::from_str(CASE).unwrap();
    let original = input["notes"][0]["texte"].as_str().unwrap();
    let note = original_note(&input);
    let preview = selection(&input, &note);
    println!("Aperçu fictif · aucun envoi");
    for source in preview.sources() {
        println!("{} v{} · {}", source.id, source.revision, source.text);
    }
    println!("\nPropositions simulées à relire");
    for item in simulated_response(input["micro_personnel_confirme"].as_bool().unwrap()) {
        let source = preview.resolve("demo-pdf", &item.evidence).unwrap();
        let Origin::FinalSegment { start_s } = source.origin else {
            unreachable!()
        };
        println!(
            "{} · {}{}{}",
            item.kind,
            item.text,
            item.owner.map_or(String::new(), |s| format!(" · {s}")),
            item.date.map_or(String::new(), |s| format!(" · {s}"))
        );
        println!(
            "  ↳ {} · {:02}:{:02} · {}",
            source.id,
            start_s / 60,
            start_s % 60,
            item.evidence.quote
        );
    }
    assert_eq!(note.text(), original);
    println!("\nNote privée inchangée.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use carnet_core::review::ProofError;

    #[test]
    fn only_selected_public_sources_can_support_the_simulated_response() {
        let mut input: Value = serde_json::from_str(CASE).unwrap();
        let expected = input["attendus"].take();
        let note = original_note(&input);
        let preview = selection(&input, &note);
        let ids: Vec<_> = preview.sources().map(|s| s.id).collect();
        assert_eq!(ids, ["S41", "S45", "S46"]);
        let items = simulated_response(input["micro_personnel_confirme"].as_bool().unwrap());
        let facts = expected["faits"].as_array().unwrap();
        assert_eq!(items.len(), facts.len());
        for (item, fact) in items.iter().zip(facts) {
            let source = preview.resolve("demo-pdf", &item.evidence).unwrap();
            assert_eq!(fact["type"], item.kind);
            assert_eq!(fact["sens"], item.text);
            assert_eq!(fact["preuves"][0], source.id);
            assert_eq!(fact["responsable"].as_str(), item.owner);
            assert_eq!(fact["date"].as_str(), item.date);
        }
        assert_eq!(simulated_response(false)[2].owner, None);
        assert_eq!(note.text(), input["notes"][0]["texte"].as_str().unwrap());
    }

    #[test]
    fn keeps_selection_order_and_rejects_an_id_shared_with_a_private_note() {
        let input: Value = serde_json::from_str(CASE).unwrap();
        let note = original_note(&input);
        let preview = selection(&input, &note);
        let first = *preview.sources().next().unwrap();
        let second = Source {
            id: "S100",
            ..first
        };
        let ordered = Preview::from_selection("demo-pdf", [first, second]).unwrap();
        assert_eq!(
            ordered.sources().map(|s| s.id).collect::<Vec<_>>(),
            ["S41", "S100"]
        );
        let private = Source {
            origin: Origin::Note { private: true },
            ..first
        };
        assert_eq!(
            Preview::from_selection("demo-pdf", [private, first]).err(),
            Some(ProofError::AmbiguousId)
        );
    }

    #[test]
    fn rejects_ambiguous_or_foreign_sources_before_preview() {
        let input: Value = serde_json::from_str(CASE).unwrap();
        let note = original_note(&input);
        let preview = selection(&input, &note);
        let source = *preview.sources().next().unwrap();
        assert_eq!(
            Preview::from_selection("other", [source]).err(),
            Some(ProofError::WrongSession)
        );
        assert_eq!(
            Preview::from_selection("demo-pdf", [source, source]).err(),
            Some(ProofError::AmbiguousId)
        );
    }

    #[test]
    fn rejects_private_missing_stale_or_unrelated_evidence() {
        let input: Value = serde_json::from_str(CASE).unwrap();
        let note = original_note(&input);
        let preview = selection(&input, &note);
        let mut citation = Citation {
            id: "S45",
            revision: 1,
            quote: "sondage",
        };
        assert_eq!(
            preview.resolve("other", &citation).err(),
            Some(ProofError::WrongSession)
        );
        for (id, revision, quote, error) in [
            ("N3", 1, "mémoire", ProofError::MissingSource),
            ("S99", 1, "sondage", ProofError::MissingSource),
            ("S45", 2, "sondage", ProofError::StaleRevision),
            ("S45", 1, "programme entier", ProofError::InvalidQuote),
            ("S45", 1, " ", ProofError::InvalidQuote),
        ] {
            citation = Citation {
                id,
                revision,
                quote,
            };
            assert_eq!(preview.resolve("demo-pdf", &citation).err(), Some(error));
        }
    }
}
