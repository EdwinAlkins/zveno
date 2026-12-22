//! Relecture de réponses fictives, sans fournisseur ni périphérique.
mod common;
use carnet_core::{Decision, NoteId, Proposal, Review};
use common::*;
use zveno::storage::{Ack, ChangePassage, Request, Saver, Store};

#[test]
fn relivraison_sans_ecraser_la_revue_et_export_sans_ajout_perime() {
    let dir = scratch("r02", "relivraison");
    populate(&dir, &["A"]);
    let (mut store, book) = Store::open(&dir).unwrap();
    let accepted = from_note("A");
    let make = |text: &str| {
        Proposal::new(
            accepted.id().clone(),
            sid("A"),
            accepted.kind().clone(),
            text,
            accepted.evidence().to_vec(),
        )
        .unwrap()
    };
    let late = make(accepted.text());
    store.save_proposal(&late).unwrap();
    assert!(store.save_proposal(&make("collision")).is_err());
    let mut conflicting = late.clone();
    conflicting.decide(Decision::Reject).unwrap();
    assert!(store.save_proposal(&conflicting).is_err());
    let saved = store.load_proposals(&sid("A")).unwrap();
    assert_eq!(saved.len(), 2);
    assert!(saved.contains(&accepted));
    let (saver, acks) = Saver::spawn(store, book, || {});
    let export = || {
        saver
            .send(Request::Export {
                note: NoteId::new("note-A").unwrap(),
                choice: Default::default(),
                dir: None,
            })
            .unwrap();
        let Ack::Export { text: Ok(text), .. } = acks.recv().unwrap() else {
            panic!()
        };
        text
    };
    assert!(export().contains(accepted.text()));
    apply(
        &saver,
        &acks,
        edit("A", "changement", 2, "Correction intercalaire"),
    )
    .unwrap();
    let text = export();
    assert!(text.contains("Correction intercalaire"));
    assert!(!text.contains(accepted.text()));
    let (mut store, book) = saver.close();
    store.save_proposal(&late).unwrap();
    let segment = segment("A");
    store
        .change_passage(&ChangePassage {
            session: sid("A"),
            id: segment.id,
            expected: segment.revision,
            text: None,
        })
        .unwrap();
    let view = store.inspect_proposals(&book, &sid("A")).unwrap();
    assert_eq!(view.len(), 1);
    assert!(!format!("{view:?}").contains("MARQ-SEG"));
    assert!(view[0].current().is_none());
    assert_eq!(
        store.load_proposals(&sid("A")).unwrap()[0].review(),
        Review::Accepted
    );
}
