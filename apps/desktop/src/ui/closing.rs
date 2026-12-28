//! Fermeture de la fenêtre : attendre la sauvegarde du brouillon et la fin du traitement
//! de la parole, ou masquer la fenêtre quand l'icône de la barre du haut existe.
use super::*;
use carnet_core::{t, tf};

impl Carnet {
    /// Fermeture demandée. Renvoie vrai si elle peut avoir lieu tout de suite.
    pub fn close_requested(&mut self) -> bool {
        self.devices.close();
        self.stop_capture(false);
        self.stop_dictation();
        if matches!(self.closing, Some(Closing::Failed(_))) {
            return false;
        }
        self.flush();
        self.closing = self.closing_status();
        self.closing.is_none()
    }

    /// Ouvrir un résultat ne doit pas masquer un échec sur la note que l'on vient de quitter.
    pub(super) fn closing_status(&self) -> Option<Closing> {
        if let Some(err) = &self.verbatim.error {
            return Some(Closing::Failed(tf!(
                "Verbatim · {err}",
                "Transcript · {err}"
            )));
        }
        if let Some(err) = self.ending.as_ref().and_then(|e| e.error.as_ref()) {
            return Some(Closing::Failed(tf!(
                "Fin de la réunion · {err}",
                "End of the meeting · {err}"
            )));
        }
        if self.reading.editing.is_some() && !self.reading.saving {
            return Some(Closing::Failed(
                t!(
                    "Modification d’un ajout en cours",
                    "An item is being edited"
                )
                .into(),
            ));
        }
        if self.verbatim.view.unfinished() {
            return Some(Closing::Failed(
                t!(
                    "Correction du passage en cours",
                    "A passage is being corrected"
                )
                .into(),
            ));
        }
        let mut status = (self.reading.saving
            || self.verbatim.view.saving
            || self.recorder.draining()
            || self.dictating()
            || self.capture_session.is_some())
        .then_some(Closing::Waiting);
        for editor in self.open.iter().chain(self.others.values()) {
            match editor.draft.status() {
                SaveStatus::Saved(_) => {}
                SaveStatus::Modified => status = Some(Closing::Waiting),
                SaveStatus::Failed(err) => {
                    return Some(Closing::Failed(format!("{} · {err}", editor.title)));
                }
            }
        }
        status
    }

    pub(super) fn closing_window(&mut self, ctx: &egui::Context) {
        let Some(closing) = self.closing.clone() else {
            return;
        };
        match closing {
            Closing::Waiting => {
                self.closing = self.closing_status();
                if self.closing.is_none() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    return;
                }
                if matches!(self.closing, Some(Closing::Failed(_))) {
                    return;
                }
                egui::Window::new(t!("Fermeture", "Closing"))
                    .collapsible(false)
                    .show(ctx, |ui| {
                        ui.label(t!(
                            "Sauvegarde en cours avant de fermer…",
                            "Saving before closing…"
                        ))
                    });
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Closing::Failed(err) => {
                let (mut stay, mut quit) = (false, false);
                egui::Window::new(t!("Sauvegarde incomplète", "Not everything was saved"))
                    .collapsible(false)
                    .show(ctx, |ui| {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            tf!(
                                "La dernière modification n'est pas enregistrée : {err}",
                                "The last change is not saved: {err}"
                            ),
                        );
                        ui.horizontal(|ui| {
                            stay = ui
                                .add(super::theme::primary(
                                    ui,
                                    t!("Rester et réessayer", "Stay and try again"),
                                ))
                                .clicked();
                            quit = ui
                                .button(t!(
                                    "Quitter sans cette modification",
                                    "Quit without this change"
                                ))
                                .clicked();
                        });
                    });
                if stay {
                    self.retry_voice();
                    self.retry_ending();
                    self.closing = None;
                }
                if quit {
                    self.closing = None;
                    self.discard_on_close = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }
}
