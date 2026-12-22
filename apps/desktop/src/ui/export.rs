//! Export Markdown et mail de suivi (L05) : feuille modale, aperçu relu par le thread de
//! sauvegarde, écriture du fichier sur demande seulement.
use super::*;
use carnet_core::{t, tf};

/// Panneau d'export : aperçu exact de la révision sauvegardée, puis écriture sur demande.
pub struct ExportPanel {
    pub note: NoteId,
    pub dir: String,
    pub include_private: bool,
    /// L05 · Brouillon de mail de suivi à copier.
    pub follow_up: bool,
    pub revision: Option<RevisionNumber>,
    pub preview: Option<Result<String, String>>,
    pub message: Option<String>,
}

pub(super) fn default_export_dir() -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let docs = home.as_ref().map(|h| h.join("Documents"));
    docs.filter(|d| d.is_dir())
        .or(home)
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

impl Carnet {
    /// Ouvre le panneau d'export de la note ouverte, après avoir sauvegardé le brouillon.
    pub fn start_export(&mut self) {
        let Some(note) = self.open_note().cloned() else {
            return;
        };
        self.flush();
        self.export = Some(ExportPanel {
            note,
            dir: default_export_dir(),
            include_private: false,
            follow_up: false,
            revision: None,
            preview: None,
            message: None,
        });
        self.request_export(false);
    }

    /// Demande l'aperçu, ou l'écriture si `write`, avec le choix courant.
    pub fn request_export(&mut self, write: bool) {
        let Some(panel) = &mut self.export else {
            return;
        };
        let request = Request::Export {
            note: panel.note.clone(),
            choice: carnet_core::export::Choice {
                include_private: panel.include_private && !panel.follow_up,
                follow_up: panel.follow_up,
            },
            dir: write.then(|| std::path::PathBuf::from(panel.dir.trim())),
        };
        if !write {
            panel.preview = None;
        }
        panel.message = Some(
            if write {
                t!("Écriture…", "Writing…")
            } else {
                t!("Préparation de l'aperçu…", "Preparing the preview…")
            }
            .into(),
        );
        if let Err(err) = self.send(request)
            && let Some(panel) = &mut self.export
        {
            panel.message = Some(err);
        }
    }

    /// Feuille d'export centrée et modale : elle bloque le reste de l'interface, se ferme par
    /// Échap, par un clic à côté ou dès que la note ouverte change.
    pub(super) fn export_window(&mut self, ctx: &egui::Context) {
        if self
            .export
            .as_ref()
            .is_some_and(|e| self.open_note() != Some(&e.note) || self.devices.visible)
        {
            self.export = None;
        }
        let Some(panel) = &mut self.export else {
            return;
        };
        let p = theme::palette(ctx);
        let (mut open, mut refresh, mut write) = (true, false, false);
        let modal = egui::Modal::new(egui::Id::unique("carnet-export"))
            .frame(
                egui::Frame::new()
                    .fill(p.paper)
                    .stroke(egui::Stroke::new(1., p.rule))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(ui.ctx().content_rect().width().clamp(320., 560.) - 40.);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(t!("Exporter", "Export")).font(theme::title(ui, 22.)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button(t!("Fermer", "Close")).clicked() {
                            open = false;
                        }
                    });
                });
                ui.add_space(8.);
                ui.horizontal(|ui| {
                    refresh |= ui
                        .selectable_value(&mut panel.follow_up, false, t!("Compte rendu", "Summary"))
                        .changed();
                    refresh |= ui
                        .selectable_value(&mut panel.follow_up, true, t!("Mail de suivi", "Follow-up email"))
                        .changed();
                });
                if panel.follow_up {
                    ui.label(t!("Décisions, actions et questions acceptées seulement. Zveno n'envoie rien : copiez le texte dans votre messagerie.", "Accepted decisions, actions and questions only. Zveno sends nothing: copy the text into your email client."));
                } else {
                    refresh |= super::theme::checkbox(ui, true, &mut panel.include_private, t!("Inclure les blocs privés", "Include private blocks"))
                        .changed();
                    ui.label(t!("Exclus : verbatim brut et propositions non acceptées.", "Not included: raw transcript and suggestions you have not accepted."));
                }
                if !panel.follow_up {
                    ui.add_space(4.);
                    ui.horizontal(|ui| {
                        ui.label(t!("Dossier", "Folder"));
                        ui.add(
                            egui::TextEdit::singleline(&mut panel.dir)
                                .desired_width(ui.available_width()),
                        );
                    });
                }
                ui.add_space(6.);
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1., p.rule))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("export-apercu")
                    .max_height(260.0)
                    .auto_shrink([false, true])
                    .show(ui, |ui| match &panel.preview {
                        Some(Ok(text)) => {
                            ui.label(egui::RichText::new(text).size(super::theme::SECONDARY));
                        }
                        Some(Err(err)) => {
                            ui.colored_label(ui.visuals().error_fg_color, err);
                        }
                        None => {
                            ui.label("…");
                        }
                    });
                    });
                let ready = matches!(panel.preview, Some(Ok(_)));
                ui.add_space(10.);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if panel.follow_up {
                        if let Some(Ok(text)) = &panel.preview
                            && ui.add(theme::primary(ui, t!("Copier le mail", "Copy email"))).clicked()
                        {
                            ui.ctx().copy_text(text.clone());
                            panel.message = Some(t!("Mail copié.", "Email copied.").into());
                        }
                    } else {
                        write = ui
                            .add_enabled(ready, theme::primary(ui, t!("Exporter en Markdown", "Export as Markdown")))
                            .clicked();
                    }
                    if let Some(rev) = panel.revision {
                        ui.label(
                            egui::RichText::new(tf!("Version {} de la note", "Note version {}", rev.get()))
                                .size(super::theme::SMALL)
                                .color(p.muted),
                        );
                    }
                });
                if let Some(message) = &panel.message {
                    ui.label(message);
                }
            });
        if modal.should_close() {
            open = false;
        }
        if !open {
            self.export = None;
        } else if refresh {
            self.request_export(false);
        } else if write {
            self.request_export(true);
        }
    }
}
