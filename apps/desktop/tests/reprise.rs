mod common;
use common::*;
use eframe::egui;
use zveno::{storage::Store, ui::Carnet};

#[test]
fn capture_interrompue_signalee_dans_la_note() {
    let dir = scratch("c01", "bandeau");
    populate(&dir, &["A", "B"]);
    let (mut store, _) = Store::open(&dir).unwrap();
    store.reopen_session(&sid("A")).unwrap();
    drop(store);
    let (store, book) = Store::open(&dir).unwrap();
    let mut ui = Carnet::new(store, book, || {});
    let ctx = egui::Context::default();
    for name in ["B", "A"] {
        ui.open(&carnet_core::NoteId::new(format!("note-{name}")).unwrap());
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1250., 850.),
                )),
                ..Default::default()
            },
            |root| ui.frame(root),
        );
        let shown=out.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text().contains("Capture interrompue")));
        out.drop_without_applying_deltas();
        assert_eq!(shown, name == "A");
    }
}

#[test]
fn fin_normale_et_purge_du_temoin() {
    use zveno::storage::Erasure;
    let dir = scratch("c01", "fin");
    populate(&dir, &["A", "B"]);
    let (mut store, _) = Store::open(&dir).unwrap();
    for s in ["A", "B"] {
        store.reopen_session(&sid(s)).unwrap();
    }
    store.end_session(&sid("B"), T0).unwrap();
    drop(store);
    let (mut store, _) = Store::open(&dir).unwrap();
    let marks = store.interrupted_captures().unwrap();
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[&sid("A")].confirmed, [0, 1]);
    store.reopen_session(&sid("A")).unwrap();
    store.end_session(&sid("A"), T0).unwrap();
    assert_eq!(store.interrupted_captures().unwrap(), marks);
    store.erase(&sid("A"), Erasure::Verbatim, T0).unwrap();
    assert!(store.interrupted_captures().unwrap().is_empty());
}
