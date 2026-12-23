//! Aides des tests unitaires : dossier jetable et image egui sans écran.
use eframe::egui;
use std::path::PathBuf;

/// Chemin temporaire propre à cet appel. Le dossier n'est pas créé.
pub(crate) fn temp_dir(name: &str) -> PathBuf {
    let nonce = crate::system::now_nanos();
    std::env::temp_dir().join(format!("zveno-{name}-{}-{nonce}", std::process::id()))
}

/// Image d'essai sans écran, à la taille donnée.
pub(crate) fn screen(width: f32, height: f32, events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, height),
        )),
        events,
        ..Default::default()
    }
}
