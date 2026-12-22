//! Barre du haut : navigation, état de sauvegarde, commandes de capture et menu.
use super::*;
use carnet_core::{t, tf};

impl Carnet {
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let capture = self.recorder.status();
        let p = theme::palette(ui.ctx());
        if self.custom_window {
            let bar = ui.max_rect().expand2(egui::vec2(0., 8.));
            window::drag_area(ui, bar, "barre-commandes");
        }
        ui.horizontal(|ui| {
            if !self.show_home && self.custom_window {
                ui.add_space(2.);
                window::traffic_lights(ui);
                ui.add_space(10.);
            }
            if !self.show_home && icons::toggle_sidebar(ui) {
                self.show_home = true;
            }
            let note = !self.devices.visible && !self.browsing();
            if self.devices.visible {
                if ui.button(t!("‹  Retour", "‹  Back")).clicked() {
                    self.devices.close();
                }
            } else if !self.show_home && ui.button(t!("Accueil", "Home")).clicked() {
                self.browse(None);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.devices.visible && self.devices.busy() {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(t!("Arrêter le test", "Stop test"))
                                    .color(p.accent),
                            )
                            .fill(p.accent_soft)
                            .corner_radius(16.),
                        )
                        .clicked()
                    {
                        self.devices.stop();
                    }
                    return;
                }
                if !note && capture.phase == carnet_core::capture::Phase::Idle && !capture.closing {
                    if ui
                        .add(
                            egui::Button::new(t!("+  Nouvelle note", "+  New note"))
                                .corner_radius(18.)
                                .stroke(egui::Stroke::new(1., p.rule))
                                .fill(p.surface)
                                .min_size(egui::vec2(136., 33.)),
                        )
                        .on_hover_text("Ctrl+N")
                        .clicked()
                    {
                        self.new_note();
                    }
                    if !self.show_home
                        && !self.devices.visible
                        && ui.button(t!("Réglages", "Settings")).clicked()
                    {
                        self.settings();
                    }
                    return;
                }
                if note {
                    ui.menu_button("•••", |ui| {
                        if ui.button(t!("Réglages audio", "Audio settings")).clicked() {
                            self.settings();
                            ui.close();
                        }
                        if ui.button(t!("Nouvelle note", "New note")).clicked() {
                            self.new_note();
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                self.open.is_some(),
                                egui::Button::new(t!("Relire les ajouts", "Review items")),
                            )
                            .clicked()
                        {
                            self.show_review();
                            ui.close();
                        }
                        if ui
                            .toggle_value(&mut self.show_preview, t!("Aperçu", "Preview"))
                            .changed()
                        {
                            self.reading.visible = false;
                            self.show_verbatim = false;
                        }
                        if ui
                            .toggle_value(&mut self.show_verbatim, t!("Verbatim", "Transcript"))
                            .changed()
                        {
                            self.show_preview = false;
                            ui.close();
                        }
                        if ui
                            .add_enabled(
                                self.open.is_some(),
                                egui::Button::new(t!("Exporter…", "Export…")),
                            )
                            .clicked()
                        {
                            self.start_export();
                            ui.close();
                        }
                    })
                    .response
                    .on_hover_text(t!("Plus d'actions", "More actions"));
                }
                if !self.devices.busy() {
                    self.capture_controls(ui, &capture);
                }
                if ui.available_width() < 130.
                    && !matches!(self.status(), Some(SaveStatus::Failed(_)))
                {
                    return;
                }
                let status = match self.status() {
                    None => String::new(),
                    Some(SaveStatus::Saved(_)) => t!("Sauvegardé", "Saved").to_owned(),
                    Some(SaveStatus::Modified) => t!("Sauvegarde…", "Saving…").to_owned(),
                    Some(SaveStatus::Failed(err)) => {
                        tf!("Échec de sauvegarde : {err}", "Could not save: {err}")
                    }
                };
                let failed = matches!(self.status(), Some(SaveStatus::Failed(_)));
                let detail = match self.status() {
                    Some(SaveStatus::Saved(rev)) => tf!("Révision {}", "Revision {}", rev.get()),
                    _ => t!(
                        "Sauvegarde locale automatique",
                        "Saved locally and automatically"
                    )
                    .to_owned(),
                };
                ui.label(egui::RichText::new(status).small().color(if failed {
                    p.signal
                } else {
                    p.muted
                }))
                .on_hover_text(detail);
            });
        });
        recording::indicators(ui, &capture, &self.recorder);
        if let Some(error) = &self.verbatim.error {
            ui.colored_label(
                p.signal,
                tf!(
                    "Verbatim non sauvegardé · {error}",
                    "Transcript not saved · {error}"
                ),
            );
            if ui
                .button(t!("Réessayer la sauvegarde", "Try saving again"))
                .clicked()
            {
                self.retry_voice();
            }
        }
        if self.verbatim.rejected > 0 {
            ui.colored_label(
                p.signal,
                tf!(
                    "{} passage(s) du verbatim refusé(s) par la base · les autres sont sauvegardés",
                    "{} transcript passage(s) rejected by the database · the others are saved",
                    self.verbatim.rejected
                ),
            );
        }
        if let Some(err) = self.errors.last() {
            ui.colored_label(p.signal, err);
        }
    }
}
