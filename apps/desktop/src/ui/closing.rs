//! Fermeture de la fenêtre : attendre la sauvegarde du brouillon et la fin du traitement
//! de la parole, ou masquer la fenêtre quand l'icône de la barre du haut existe.
use super::*;
use crate::i18n::tr;

impl Zveno {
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
            return Some(Closing::Failed(tr!(
                "closing-transcript-error",
                error = err
            )));
        }
        if let Some(err) = self.ending.as_ref().and_then(|e| e.error.as_ref()) {
            return Some(Closing::Failed(tr!("closing-end-error", error = err)));
        }
        if self.reading.editing.is_some() && !self.reading.saving {
            return Some(Closing::Failed(tr!("closing-item-edited").into()));
        }
        if self.verbatim.view.unfinished() {
            return Some(Closing::Failed(tr!("closing-passage-edited").into()));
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
                egui::Window::new(tr!("closing-title"))
                    .collapsible(false)
                    .show(ctx, |ui| ui.label(tr!("closing-saving")));
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            Closing::Failed(err) => {
                let (mut stay, mut quit) = (false, false);
                egui::Window::new(tr!("closing-incomplete"))
                    .collapsible(false)
                    .show(ctx, |ui| {
                        ui.colored_label(
                            ui.visuals().error_fg_color,
                            tr!("closing-last-change", error = err),
                        );
                        ui.horizontal(|ui| {
                            stay = ui
                                .add(super::theme::primary(ui, tr!("closing-stay")))
                                .clicked();
                            quit = ui.button(tr!("closing-quit")).clicked();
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
