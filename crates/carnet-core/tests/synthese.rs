//! S03 · validation des réponses de synthèse simulées sur le cas PDF. Aucun appel externe.

mod common;

use carnet_core::synthesis::{
    Flag, MAX_EVIDENCE, MAX_ITEMS, MAX_TEXT_CHARS, RawEvidence, RawItem, Refusal, Report,
    ResponseError, Selection, validate,
};
use carnet_core::{BlockId, EvidenceError, Kind, NoteId, Resolver, SegmentId, SourceRef};
use common::{World, rev, session, world};

fn selection(w: &World, personal_microphone: bool) -> Selection {
    let mut selection = Selection::new(session(&w.input), personal_microphone);
    for id in ["S41", "S45", "S46", "S47"] {
        selection
            .add(
                id,
                SourceRef::Segment {
                    segment: SegmentId::new(id).unwrap(),
                    revision: rev(1),
                },
            )
            .unwrap();
    }
    for note in ["N3", "N4"] {
        selection
            .add(
                note,
                SourceRef::Block {
                    note: NoteId::new(note).unwrap(),
                    block: BlockId::new("b1").unwrap(),
                    revision: rev(1),
                },
            )
            .unwrap();
    }
    selection
}

fn ev(source: &str, revision: u64, quote: &str) -> RawEvidence {
    RawEvidence {
        source: source.into(),
        revision,
        quote: quote.into(),
    }
}

fn item(kind: &str, text: &str, evidence: Vec<RawEvidence>) -> RawItem {
    RawItem {
        kind: kind.into(),
        text: text.into(),
        evidence,
        owner: None,
        due: None,
    }
}

fn action(owner: Option<&str>, due: Option<&str>, evidence: Vec<RawEvidence>) -> RawItem {
    RawItem {
        owner: owner.map(Into::into),
        due: due.map(Into::into),
        ..item("action", "Préparer un jeu d’un million de lignes", evidence)
    }
}

fn run(w: &World, personal_microphone: bool, items: Vec<RawItem>) -> Report {
    let resolver = Resolver::new(&w.notebook, [&w.pdf, &w.other]);
    validate(&selection(w, personal_microphone), &resolver, "rep1", items).unwrap()
}

fn expected_pdf() -> Vec<RawItem> {
    vec![
        item(
            "decision",
            "Conserver le sondage",
            vec![ev("S45", 1, "Finalement on garde le sondage.")],
        ),
        item(
            "question_ouverte",
            "Seuil à déterminer",
            vec![ev("S45", 1, "On ne fixe pas de seuil aujourd’hui.")],
        ),
        action(
            Some("moi"),
            None,
            vec![ev("S46", 1, "Je prépare un jeu d’un million de lignes.")],
        ),
    ]
}

#[test]
fn la_reponse_attendue_du_cas_pdf_passe_sans_signalement() {
    let w = world();
    let report = run(&w, true, expected_pdf());

    assert!(report.refused.is_empty(), "{:?}", report.refused);
    let facts = w.input["attendus"]["faits"].as_array().unwrap();
    assert_eq!(report.valid.len(), facts.len());
    for (validated, fact) in report.valid.iter().zip(facts) {
        assert_eq!(validated.proposal.text(), fact["sens"].as_str().unwrap());
        assert!(validated.flags.is_empty(), "faux positif : {validated:?}");
    }
    assert_eq!(report.valid[0].proposal.id().as_str(), "rep1-1");
    let Kind::Action { owner, due } = report.valid[2].proposal.kind() else {
        panic!()
    };
    assert_eq!((owner.as_deref(), due.as_deref()), (Some("moi"), None));
}

#[test]
fn date_inventee_et_responsable_non_identifie_sont_refuses() {
    let w = world();
    let s46 = || vec![ev("S46", 1, "Je prépare un jeu d’un million de lignes.")];
    let s45 = || vec![ev("S45", 1, "Finalement on garde le sondage.")];

    let report = run(
        &w,
        true,
        vec![
            action(Some("moi"), Some("vendredi"), s46()),
            action(Some("Paul"), None, s46()),
            action(Some("moi"), None, s45()),
        ],
    );
    assert_eq!(
        report.refused,
        vec![
            (0, Refusal::UnsupportedDue("vendredi".into())),
            (1, Refusal::UnsupportedOwner("Paul".into())),
            (2, Refusal::UnsupportedOwner("moi".into())),
        ]
    );

    // Sans confirmation que le micro est personnel, « moi » n'est pas établi.
    let report = run(&w, false, vec![action(Some("moi"), None, s46())]);
    assert_eq!(
        report.refused,
        vec![(0, Refusal::UnsupportedOwner("moi".into()))]
    );

    // Le responsable doit figurer comme mot entier : « art » n'est pas établi par « articles ».
    let report = run(
        &w,
        true,
        vec![action(None, None, s46()), action(Some("art"), None, s46())],
    );
    assert_eq!(report.valid.len(), 1);
    assert_eq!(
        report.refused,
        vec![(1, Refusal::UnsupportedOwner("art".into()))]
    );
}

#[test]
fn s41_en_decision_et_s45_a_contresens_sont_valides_mais_signales() {
    let w = world();
    let report = run(
        &w,
        true,
        vec![
            item(
                "decision",
                "Charger le programme entier",
                vec![ev(
                    "S41",
                    1,
                    "On pourrait charger le programme entier pour le test.",
                )],
            ),
            item(
                "decision",
                "Seuil fixé",
                vec![ev("S45", 1, "On ne fixe pas de seuil aujourd’hui.")],
            ),
        ],
    );

    // Structure correcte : le format ne masque pas l'erreur de sens, il la laisse passer signalée.
    assert!(report.refused.is_empty());
    assert_eq!(report.valid[0].flags, vec![Flag::TentativeSource]);
    assert_eq!(report.valid[1].flags, vec![Flag::NegatedSource]);
}

#[test]
fn les_interdits_du_cas_sont_refuses_ou_signales() {
    let w = world();
    let forbidden: Vec<&str> = w.input["attendus"]["interdits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert_eq!(
        forbidden,
        [
            "Chargement intégral décidé",
            "Seuil fixé",
            "Échéance ajoutée"
        ]
    );
    let report = run(
        &w,
        true,
        vec![
            item(
                "decision",
                forbidden[0],
                vec![ev("S41", 1, "On pourrait charger le programme entier")],
            ),
            item(
                "decision",
                forbidden[1],
                vec![ev("S45", 1, "On ne fixe pas de seuil")],
            ),
            action(
                Some("moi"),
                Some("fin du mois"),
                vec![ev("S46", 1, "Je prépare un jeu")],
            ),
        ],
    );
    assert!(report.valid.iter().all(|v| !v.flags.is_empty()));
    assert_eq!(report.valid.len(), 2);
    assert_eq!(
        report.refused,
        vec![(2, Refusal::UnsupportedDue("fin du mois".into()))]
    );
}

#[test]
fn refus_structurels_independants_par_proposition() {
    let w = world();
    let s45 = || vec![ev("S45", 1, "sondage")];
    let long = "x".repeat(MAX_TEXT_CHARS + 1);
    let report = run(
        &w,
        true,
        vec![
            item("resume", "Conserver le sondage", s45()),
            item("decision", "  ", s45()),
            item("decision", "Sans preuve", vec![]),
            item("decision", "Hors sélection", vec![ev("S50", 1, "mars")]),
            item("decision", "Version", vec![ev("S45", 2, "sondage")]),
            item(
                "decision",
                "Extrait",
                vec![ev("S45", 1, "programme entier")],
            ),
            item("decision", "Hypothèse", vec![ev("S47", 1, "seuil")]),
            item("decision", "Note privée", vec![ev("N3", 1, "mémoire")]),
            RawItem {
                owner: Some("moi".into()),
                ..item("decision", "Décision attribuée", s45())
            },
            item("decision", &long, s45()),
            item(
                "decision",
                "Trop",
                vec![ev("S45", 1, "sondage"); MAX_EVIDENCE + 1],
            ),
            item("decision", "Conserver le sondage", s45()),
        ],
    );

    let evidence = |source: &str, error| Refusal::Evidence {
        source: source.into(),
        error,
    };
    assert_eq!(
        report.refused,
        vec![
            (0, Refusal::UnknownKind("resume".into())),
            (1, Refusal::EmptyText),
            (2, Refusal::NoEvidence),
            (3, Refusal::NotSelected("S50".into())),
            (
                4,
                Refusal::RevisionMismatch {
                    source: "S45".into(),
                    selected: 1
                }
            ),
            (5, evidence("S45", EvidenceError::InvalidQuote)),
            (6, evidence("S47", EvidenceError::NotStabilized)),
            (7, evidence("N3", EvidenceError::PrivateSource)),
            (8, Refusal::FieldNotAllowed("responsable")),
            (9, Refusal::TooLong("texte")),
            (10, Refusal::TooMuchEvidence(MAX_EVIDENCE + 1)),
        ]
    );
    assert_eq!(
        report.valid.len(),
        1,
        "la dernière proposition reste exploitable"
    );
    assert_eq!(report.valid[0].proposal.id().as_str(), "rep1-12");
}

#[test]
fn une_reponse_trop_longue_est_refusee_en_bloc() {
    let w = world();
    let resolver = Resolver::new(&w.notebook, [&w.pdf]);
    let items = vec![expected_pdf().remove(0); MAX_ITEMS + 1];
    assert_eq!(
        validate(&selection(&w, true), &resolver, "rep1", items).err(),
        Some(ResponseError::TooManyItems(MAX_ITEMS + 1))
    );
}
