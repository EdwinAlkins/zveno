//! Compte rendu de fin de réunion écrit dans la note, avec un faux moteur local scripté.
//! Processus à part : il règle l'environnement.

mod common;

use std::time::Duration;

use carnet_core::NoteId;
use eframe::egui;
use zveno::storage::Store;
use zveno::ui::Carnet;

fn frame(
    ctx: &egui::Context,
    carnet: &mut Carnet,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Pos2)> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1200.0, 800.0),
        )),
        events,
        ..Default::default()
    };
    let out = ctx.run_ui(input, |ui| carnet.frame(ui));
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

#[test]
fn compte_rendu_ecrit_dans_la_note_sans_toucher_au_texte() {
    use std::os::unix::fs::PermissionsExt;
    let dir = common::scratch("compte-rendu", "faux-moteur");
    common::populate(&dir, &["A"]);
    let engine = dir.join("moteur");
    std::fs::write(
        &engine,
        "#!/bin/sh\nprintf '1\\t1\\t1\\tready\\n'\nwhile read n; do head -c \"$n\" >>\"$0.recu\"; \
printf '5\\t5\\t5\\t{\"resume\":\"Le client fictif est relancé.\",\"points\":[{\"type\":\"action\",\"texte\":\"Paul relance le client fictif\",\"preuves\":[1]}]}\\n'; done\n",
    )
    .unwrap();
    std::fs::set_permissions(&engine, std::fs::Permissions::from_mode(0o755)).unwrap();
    let model = dir.join("modele.gguf");
    std::fs::write(&model, b"GGUF").unwrap();
    // SAFETY: seul test de ce binaire, aucun autre fil ne lit l'environnement ici.
    unsafe {
        std::env::set_var("CARNET_LLAMA", &engine);
        std::env::set_var("CARNET_LLAMA_MODELE", &model);
    }
    let (store, book) = Store::open(&dir).unwrap();
    let mut carnet = Carnet::new(store, book, || {});
    carnet.open(&NoteId::new("note-A").unwrap());
    // Notes tapées juste avant : la première parle du passage, la seconde de rien de dit.
    let typed = "MARQ-REV-A\n- Verbatim entendu ?\n- Salle Neptune";
    carnet.edit(typed.into(), std::time::Instant::now());
    carnet.show_review();
    let ctx = egui::Context::default();
    click_label(&ctx, &mut carnet, "Rédiger le compte rendu");
    let mut text = String::new();
    for _ in 0..250 {
        frame(&ctx, &mut carnet, vec![]);
        text = carnet.text().unwrap_or_default().to_owned();
        if text.contains("## Compte rendu") {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        text.starts_with(&format!(
            "{typed}\n\n## Compte rendu\n\nLe client fictif est relancé."
        )),
        "{text}"
    );
    assert!(
        text.contains("### Actions\n\n- Paul relance le client fictif\n"),
        "{text}"
    );
    assert!(text.contains("À relire."));
    let sent = std::fs::read_to_string(dir.join("moteur.recu")).unwrap();
    let (notes, passages) = sent.split_once("Transcription :").unwrap();
    assert!(notes.contains("- Verbatim entendu ?\n") && !notes.contains("Neptune"));
    assert!(!passages.contains("Verbatim entendu ?"));
    let mine = text.split("### Vos notes dans la réunion").nth(1).unwrap();
    assert!(mine.contains("« Verbatim entendu ? »") && !mine.contains("Neptune"));
    click_label(&ctx, &mut carnet, "Sources du compte rendu · 2");
    click_label(&ctx, &mut carnet, "00:00");
    for _ in 0..50 {
        frame(&ctx, &mut carnet, vec![]);
        if carnet.selected_passage().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        carnet.selected_passage().unwrap().segment,
        common::segment("A")
    );
}

fn click_label(ctx: &egui::Context, carnet: &mut Carnet, label: &str) {
    for _ in 0..60 {
        let labels = frame(ctx, carnet, vec![]);
        if let Some((_, pos)) = labels.iter().find(|(t, _)| t == label) {
            let at = *pos + egui::vec2(4., 4.);
            let click = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(ctx, carnet, vec![egui::Event::PointerMoved(at)]);
            frame(ctx, carnet, vec![click(true)]);
            frame(ctx, carnet, vec![click(false)]);
            return;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    panic!("Commande absente {label}");
}
