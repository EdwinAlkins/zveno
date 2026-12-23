//! Fenêtre sans écran : image d'entrée et textes dessinés.
use eframe::egui;

/// Image d'essai sans écran, à la taille donnée.
pub fn screen(width: f32, height: f32, events: Vec<egui::Event>) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(width, height),
        )),
        events,
        ..Default::default()
    }
}

/// Textes dessinés dans une image, avec leur position.
pub fn texts(output: egui::FullOutput) -> Vec<(String, egui::Pos2)> {
    let found = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
            _ => None,
        })
        .collect();
    output.drop_without_applying_deltas();
    found
}
