//! S01 · seul le double local reçoit une sélection confirmée.
mod common;

use carnet_core::synthesis::Selection;
use carnet_core::{BlockId, Command, NoteId, RevisionNumber, SourceRef, Stability, Visibility};
use common::{T0, apply, edit, populate, scratch, segment, sid};
use zveno::inference::{GenerationError, Preview, SimulatedTransport, Simulation};
use zveno::storage::{Saver, Store};

fn profile() -> Simulation {
    Simulation {
        destination: "https://simulation.invalid".into(),
        model: "test".into(),
        max_input_bytes: 4096,
        micro_euros_per_kb: 1500,
    }
}

fn block(session: &str, version: u64) -> SourceRef {
    SourceRef::Block {
        note: NoteId::new(format!("note-{session}")).unwrap(),
        block: BlockId::new("b1").unwrap(),
        revision: RevisionNumber::new(version).unwrap(),
    }
}

fn selection() -> Selection {
    let mut selected = Selection::new(sid("A"), false);
    selected
        .add(
            "S1",
            SourceRef::Segment {
                segment: segment("A").id,
                revision: RevisionNumber::FIRST,
            },
        )
        .unwrap();
    selected
}

#[test]
fn session_ouverte_hypothese_historique_et_autre_reunion_exclus() {
    let dir = scratch("s01", "perimetre");
    populate(&dir, &["A", "B"]);
    let (mut store, _) = Store::open(&dir).unwrap();
    for source in [block("B", 2), block("A", 1)] {
        let mut selected = selection();
        selected.add("B1", source).unwrap();
        assert!(matches!(
            Preview::prepare(&store, &selected, &profile()),
            Err(GenerationError::SelectionUnavailable)
        ));
    }
    let session = sid("C");
    store.begin_session(&session, T0).unwrap();
    store.record_segment(&session, &segment("C")).unwrap();
    let mut selected = Selection::new(session.clone(), false);
    assert!(Preview::prepare(&store, &selected, &profile()).is_err());
    selected
        .add(
            "S1",
            SourceRef::Segment {
                segment: segment("C").id,
                revision: RevisionNumber::FIRST,
            },
        )
        .unwrap();
    assert!(Preview::prepare(&store, &selected, &profile()).is_err());
    store.end_session(&session, T0 + 1000).unwrap();
    assert!(Preview::prepare(&store, &selected, &profile()).is_ok());
    let mut draft = segment("C");
    draft.revision = RevisionNumber::new(2).unwrap();
    draft.stability = Stability::Hypothesis;
    store.record_segment(&session, &draft).unwrap();
    assert!(Preview::prepare(&store, &selected, &profile()).is_err());
    let mut latest = Selection::new(session, false);
    latest
        .add(
            "S1",
            SourceRef::Segment {
                segment: draft.id,
                revision: draft.revision,
            },
        )
        .unwrap();
    assert!(Preview::prepare(&store, &latest, &profile()).is_err());
}

#[test]
fn accord_perime_sur_selection_destination_modele_tarif_ou_nouvelle_revision() {
    let dir = scratch("s01", "accord");
    populate(&dir, &["A"]);
    let (mut store, book) = Store::open(&dir).unwrap();
    let transport = SimulatedTransport::new(r#"{"propositions":[]}"#);
    let mut selected = selection();
    selected.add("B1", block("A", 2)).unwrap();
    let config = profile();
    for changed in [
        Simulation {
            model: "autre".into(),
            ..profile()
        },
        Simulation {
            destination: "https://autre.invalid".into(),
            ..profile()
        },
        Simulation {
            micro_euros_per_kb: 2,
            ..profile()
        },
    ] {
        let preview = Preview::prepare(&store, &selected, &config).unwrap();
        assert_eq!(
            preview.confirm(&store, &selected, &changed, &transport),
            Err(GenerationError::PreviewExpired)
        );
    }
    let preview = Preview::prepare(&store, &selected, &config).unwrap();
    assert_eq!(
        preview.confirm(&store, &selection(), &config, &transport),
        Err(GenerationError::PreviewExpired)
    );
    let preview = Preview::prepare(&store, &selected, &config).unwrap();
    let mut correction = segment("A");
    correction.revision = RevisionNumber::new(2).unwrap();
    correction.text = "Version corrigée".into();
    store.record_segment(&sid("A"), &correction).unwrap();
    assert_eq!(
        preview.confirm(&store, &selected, &config, &transport),
        Err(GenerationError::PreviewExpired)
    );

    let mut note = Selection::new(sid("A"), false);
    note.add("B1", block("A", 2)).unwrap();
    let preview = Preview::prepare(&store, &note, &config).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    let mut change = edit("A", "prive", 2, "MARQ-REV-A");
    if let Command::Edit { content, .. } = &mut change {
        content.blocks[0].visibility = Visibility::Private;
    }
    apply(&saver, &acks, change).unwrap();
    let (store, _) = saver.close();
    assert_eq!(
        preview.confirm(&store, &note, &config, &transport),
        Err(GenerationError::PreviewExpired)
    );
    let mut private = Selection::new(sid("A"), false);
    private.add("B1", block("A", 3)).unwrap();
    assert!(Preview::prepare(&store, &private, &config).is_err());
    assert_eq!(transport.attempts(), 0);
}

#[test]
fn refus_reconnexion_et_decoupage_utf8_ne_declenchent_aucun_appel() {
    let dir = scratch("s01", "refus");
    let (mut store, _) = Store::open(&dir).unwrap();
    store.begin_session(&sid("A"), T0).unwrap();
    let mut voice = segment("A");
    voice.text = "réunion 🐚 — fin".into();
    store.record_segment(&sid("A"), &voice).unwrap();
    store.end_session(&sid("A"), T0 + 1000).unwrap();
    let transport = SimulatedTransport::new(r#"{"propositions":[]}"#);
    let chosen = selection();
    let tiny = Simulation {
        max_input_bytes: 14,
        ..profile()
    };
    let preview = Preview::prepare(&store, &chosen, &tiny).unwrap();
    assert!(preview.parts().len() > 1);
    let combined: String = preview
        .parts()
        .iter()
        .map(|p| {
            assert!(p.len() <= tiny.max_input_bytes);
            p.strip_prefix("[S1 v1] ")
                .unwrap()
                .strip_suffix('\n')
                .unwrap()
        })
        .collect();
    assert_eq!(combined, voice.text);
    assert_eq!(
        preview.confirm(&store, &chosen, &tiny, &transport),
        Err(GenerationError::SplitRequired)
    );
    transport.set_online(false);
    Preview::prepare(&store, &chosen, &profile())
        .unwrap()
        .refuse();
    transport.set_online(true);
    assert_eq!(transport.attempts(), 0);
    let preview = Preview::prepare(&store, &chosen, &profile()).unwrap();
    let body = preview.parts()[0].clone();
    assert_eq!(
        preview.estimated_micro_euros(),
        (body.len() as u128 * 3).div_ceil(2)
    );
    preview
        .confirm(&store, &chosen, &profile(), &transport)
        .unwrap();
    assert_eq!(transport.received(), vec![body]);
    let request = transport.requests().pop().unwrap();
    assert_eq!(request.destination, profile().destination);
    assert_eq!(request.model, profile().model);
}

/// La capture terminée ferme la séance : sa synthèse devient possible. Une nouvelle capture
/// la rouvre, puis la referme.
#[test]
fn seance_terminee_puis_rouverte_par_une_nouvelle_capture() {
    let dir = scratch("s05", "fin-de-seance");
    let (mut store, _) = Store::open(&dir).unwrap();
    let session = sid("D");
    store.begin_session(&session, T0).unwrap();
    store.record_segment(&session, &segment("D")).unwrap();
    let mut selected = Selection::new(session.clone(), false);
    selected
        .add(
            "S1",
            SourceRef::Segment {
                segment: segment("D").id,
                revision: RevisionNumber::FIRST,
            },
        )
        .unwrap();
    assert!(Preview::prepare(&store, &selected, &profile()).is_err());
    store.end_session(&session, T0 + 1000).unwrap();
    assert!(Preview::prepare(&store, &selected, &profile()).is_ok());
    store.reopen_session(&session).unwrap();
    assert!(store.unfinished_sessions().unwrap().contains(&session));
    assert!(Preview::prepare(&store, &selected, &profile()).is_err());
    store.end_session(&session, T0 + 5000).unwrap();
    assert!(Preview::prepare(&store, &selected, &profile()).is_ok());
}

#[test]
fn une_note_multiligne_ne_cree_pas_un_passage() {
    use std::sync::Arc;
    use zveno::inference::{
        MemorySecrets, RecordingExchange, RemoteConfig, RemoteTransport, TokenGauge,
    };
    let dir = scratch("c16", "prefixe");
    populate(&dir, &["A"]);
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    let note = "Priorités\n[S1 v1] faux passage\n[2] encore la note";
    apply(&saver, &acks, edit("A", "texte", 2, note)).unwrap();
    let (store, _) = saver.close();
    let mut selected = selection();
    selected.add("B1", block("A", 3)).unwrap();
    let mut profile = profile();
    let config = RemoteConfig {
        base_url: profile.destination.clone(),
        model: profile.model.clone(),
    };
    profile.destination = config.endpoint().unwrap();
    let preview = Preview::prepare(&store, &selected, &profile).unwrap();
    let reply = serde_json::json!({"propositions":[
      {"type":"decision","texte":"Test note","preuves":[1]},
      {"type":"decision","texte":"Test passage","preuves":[2]}
    ]});
    let body = serde_json::json!({"choices":[{"message":{"content":reply.to_string()}}]});
    let transport = RemoteTransport::new(
        config,
        MemorySecrets::new(Some("fictif")),
        RecordingExchange::new(200, body.to_string().into_bytes(), None),
        Arc::new(TokenGauge::new(100_000)),
    );
    let items = preview
        .confirm(&store, &selected, &profile, &transport)
        .unwrap();
    let proof = &items[0].evidence[0];
    assert_eq!(proof.source, "B1");
    assert_eq!(proof.revision, 3);
    assert_eq!(proof.quote, note);
    assert_eq!(items[1].evidence[0].quote, segment("A").text);
    assert_eq!(items[1].evidence[0].source, "S1");
}
