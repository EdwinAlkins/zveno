//! S03 · décodage borné des réponses simulées. Aucun appel réseau.

use zveno::inference::{MAX_RESPONSE_BYTES, ParseError, parse_response};

const PDF: &str = r#"{"propositions": [
  {"type": "decision", "texte": "Conserver le sondage",
   "preuves": [{"source": "S45", "revision": 1, "extrait": "Finalement on garde le sondage."}]},
  {"type": "action", "texte": "Préparer un jeu d’un million de lignes",
   "preuves": [{"source": "S46", "revision": 1, "extrait": "Je prépare un jeu d’un million de lignes."}],
   "responsable": "moi", "echeance": null}
]}"#;

#[test]
fn une_reponse_conforme_devient_des_objets_bruts() {
    let items = parse_response(PDF.as_bytes()).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].kind, "decision");
    assert_eq!(items[0].evidence[0].source, "S45");
    assert_eq!(items[0].owner, None);
    assert_eq!(items[1].owner.as_deref(), Some("moi"));
    assert_eq!(items[1].due, None);
}

#[test]
fn reponses_malformees_refusees_sans_recopier_le_contenu() {
    for body in [
        "",
        "pas du json",
        r#"{"propositions": [{"type": "decision"}]}"#,
        r#"{"propositions": [], "outil": "supprimer_note"}"#,
        r#"{"propositions": [{"type": "decision", "texte": "x", "preuves": [], "action": "envoyer"}]}"#,
        r#"{"propositions": [{"type": "decision", "texte": "x", "texte": "y", "preuves": []}]}"#,
        r#"{"propositions": [{"type": "decision", "texte": "x", "preuves": [{"source": "S45", "revision": -1, "extrait": "x"}]}]}"#,
        r#"{"propositions": [{"type": 3, "texte": "x", "preuves": []}]}"#,
        r#"[{"type": "decision"}]"#,
        r#"{"propositions": [{"type": "decision", "texte": "secret", "preuves": []}"#,
    ] {
        let err = parse_response(body.as_bytes()).unwrap_err();
        assert!(
            matches!(err, ParseError::Malformed { .. }),
            "{body} → {err:?}"
        );
        assert!(!format!("{err:?}").contains("secret"));
    }
}

#[test]
fn une_reponse_trop_grosse_est_refusee_avant_decodage() {
    let body = format!(
        r#"{{"propositions": [], "bourrage": "{}"}}"#,
        "x".repeat(MAX_RESPONSE_BYTES)
    );
    assert_eq!(
        parse_response(body.as_bytes()),
        Err(ParseError::TooLarge(body.len()))
    );
}

#[test]
fn chaine_complete_decodage_puis_validation_par_le_coeur() {
    use carnet_core::synthesis::{Selection, validate};
    use carnet_core::{
        Notebook, Resolver, RevisionNumber, Segment, SegmentId, SessionId, SourceRef, Stability,
        Track, Transcript,
    };

    let session = SessionId::new("demo-pdf").unwrap();
    let mut transcript = Transcript::new(session.clone());
    let mut selection = Selection::new(session, true);
    for (id, track, text) in [
        (
            "S45",
            Track::Output,
            "Finalement on garde le sondage. On ne fixe pas de seuil aujourd’hui.",
        ),
        (
            "S46",
            Track::Microphone,
            "Je prépare un jeu d’un million de lignes.",
        ),
    ] {
        let segment = SegmentId::new(id).unwrap();
        transcript
            .record(Segment {
                id: segment.clone(),
                revision: RevisionNumber::FIRST,
                track,
                start_ms: 0,
                stability: Stability::Final,
                text: text.into(),
            })
            .unwrap();
        selection
            .add(
                id,
                SourceRef::Segment {
                    segment,
                    revision: RevisionNumber::FIRST,
                },
            )
            .unwrap();
    }
    let notebook = Notebook::default();
    let resolver = Resolver::new(&notebook, [&transcript]);

    let items = parse_response(PDF.as_bytes()).unwrap();
    let report = validate(&selection, &resolver, "rep1", items).unwrap();

    assert!(report.refused.is_empty(), "{:?}", report.refused);
    assert_eq!(report.valid.len(), 2);
    assert!(report.valid.iter().all(|v| v.flags.is_empty()));
}
