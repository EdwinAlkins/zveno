//! B06 · Note reliée à une réunion : lien gardé à la réouverture, effacé avec la note ;
//! suppression d'une note par le clic droit, avec confirmation.

mod common;

use std::time::Duration;

use carnet_core::NoteId;
use eframe::egui;
use zveno::agenda::MeetingLink;
use zveno::storage::{Erasure, Store};
use zveno::ui::Carnet;

fn link() -> MeetingLink {
    MeetingLink {
        uid: "reunion-fictive@exemple.invalid".into(),
        start_utc_ms: 1_797_840_000_000,
        title: "Point fictif".into(),
    }
}

#[test]
fn lien_garde_puis_efface_avec_la_seance() {
    let dir = common::scratch("b06", "lien-stockage");
    common::populate(&dir, &["A"]);
    let note = NoteId::new("note-A").unwrap();
    {
        let (mut store, _) = Store::open(&dir).unwrap();
        store.link_meeting(&note, Some(&link())).unwrap();
        // Relier de nouveau remplace le lien.
        let mut other = link();
        other.start_utc_ms += 60_000;
        store.link_meeting(&note, Some(&other)).unwrap();
    }
    let (mut store, _) = Store::open(&dir).unwrap();
    let links = store.meeting_links().unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].1.start_utc_ms, link().start_utc_ms + 60_000);
    store.link_meeting(&note, None).unwrap();
    assert!(store.meeting_links().unwrap().is_empty());
    store.link_meeting(&note, Some(&link())).unwrap();
    store
        .erase(&common::sid("A"), Erasure::Session, 1_797_900_000_000)
        .unwrap();
    assert!(store.meeting_links().unwrap().is_empty());
}

struct Window {
    ctx: egui::Context,
    carnet: Carnet,
}

impl Window {
    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100.0, 760.0),
            )),
            events,
            ..Default::default()
        };
        let carnet = &mut self.carnet;
        let out = self.ctx.run_ui(input, |ui| carnet.frame(ui));
        let texts = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
                _ => None,
            })
            .collect();
        out.drop_without_applying_deltas();
        texts
    }

    /// Position d'un texte affiché, attendue quelques images.
    fn find(&mut self, text: &str) -> egui::Pos2 {
        for _ in 0..50 {
            if let Some((_, at)) = self.frame(vec![]).into_iter().find(|(t, _)| t == text) {
                return at + egui::vec2(4., 4.);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("« {text} » absent");
    }

    fn click(&mut self, at: egui::Pos2, button: egui::PointerButton) {
        let press = |pressed| egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Default::default(),
        };
        self.frame(vec![egui::Event::PointerMoved(at)]);
        self.frame(vec![press(true)]);
        self.frame(vec![press(false)]);
    }
}

#[test]
fn clic_droit_supprime_la_note_apres_confirmation() {
    let dir = common::scratch("b06", "suppression");
    common::populate(&dir, &["A"]);
    let note = NoteId::new("note-A").unwrap();
    Store::open(&dir)
        .unwrap()
        .0
        .link_meeting(&note, Some(&link()))
        .unwrap();
    let (store, book) = Store::open(&dir).unwrap();
    let mut w = Window {
        ctx: egui::Context::default(),
        carnet: Carnet::new(store, book, || {}),
    };
    let title = w.carnet.entries()[0].title.clone();
    let row = w.find(&title);
    w.click(row, egui::PointerButton::Secondary);
    let item = w.find("Supprimer la note…");
    w.click(item, egui::PointerButton::Primary);
    let confirm = w.find("Supprimer");
    w.click(confirm, egui::PointerButton::Primary);
    for _ in 0..100 {
        w.frame(vec![]);
        if w.carnet.entries().is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(w.carnet.entries().is_empty(), "note toujours listée");
    let (_, book) = w.carnet.shutdown().unwrap();
    assert_eq!(book.notes().count(), 0);
    let (store, book) = Store::open(&dir).unwrap();
    assert_eq!(book.notes().count(), 0);
    assert!(store.meeting_links().unwrap().is_empty());
}
