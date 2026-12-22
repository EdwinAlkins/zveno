//! B05 · Visio détectée : quand une autre application ouvre le micro, bandeau « Préparer une
//! note ». La détection elle-même (lecture des flux du serveur de son) est dans
//! `capture::meeting_apps` ; ici, seulement l'état affiché et les actions de l'utilisateur.
use super::Carnet;
use carnet_core::capture::Phase;
use carnet_core::{t, tf};
use eframe::egui;

impl Carnet {
    pub fn attach_visio(&mut self, watcher: crate::capture::meeting_apps::Watcher) {
        self.visio = Some(watcher);
    }

    /// B05 · Application qui vient d'ouvrir le micro : bandeau tant qu'aucune note n'est
    /// préparée ni la proposition écartée.
    pub(super) fn visio_events(&mut self) {
        let Some(visio) = &self.visio else { return };
        let capturing = self.recorder.status().phase != Phase::Idle;
        visio
            .capturing
            .store(capturing, std::sync::atomic::Ordering::Relaxed);
        if let Some(app) = visio.found.try_iter().last() {
            self.visio_app = Some(app);
        }
        if capturing {
            self.visio_app = None;
        }
    }

    /// Application signalée, pour le bandeau et les essais.
    pub fn visio_prompt(&self) -> Option<&str> {
        self.visio_app.as_deref()
    }

    /// Nouvelle note et choix des sources, sans démarrer.
    pub fn prepare_visio(&mut self) {
        self.visio_app = None;
        self.prepare_note(None);
    }

    pub(super) fn visio_banner(&mut self, ui: &mut egui::Ui) {
        let Some(app) = self.visio_app.clone() else {
            return;
        };
        let (mut prepare, mut dismiss) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(tf!(
                    "{app} utilise le micro",
                    "{app} is using the microphone"
                ))
                .strong(),
            );
            ui.label(t!("Une réunion commence ?", "Meeting starting?"));
            prepare = ui
                .add(super::theme::primary(
                    ui,
                    t!("Préparer une note", "Prepare a note"),
                ))
                .clicked();
            dismiss = ui.small_button(t!("Ignorer", "Dismiss")).clicked();
        });
        if prepare {
            self.prepare_visio();
        } else if dismiss {
            self.visio_app = None;
        }
    }
}
