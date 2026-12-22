//! B01 · Vie en arrière-plan : réglage du lancement à l'ouverture de session. Le fichier
//! XDG autostart est écrit ou retiré par `crate::autostart`, seulement sur un clic.
use super::{Carnet, theme};
use carnet_core::{t, tf};
use eframe::egui;

impl Carnet {
    /// B01 · Lancement à l'ouverture de session, en arrière-plan.
    pub(super) fn autostart_settings(&mut self, ui: &mut egui::Ui) {
        let Some(dir) = crate::autostart::dir() else {
            return;
        };
        theme::section(
            ui,
            t!("Ouverture de session", "Login"),
            t!(
                "Zveno attend dans la barre du haut et prévient avant les réunions. Rien n'est enregistré sans votre accord.",
                "Zveno waits in the top bar and notifies you before meetings. Nothing is recorded without your consent."
            ),
        );
        let mut on = crate::autostart::enabled_in(&dir);
        if super::theme::checkbox(
            ui,
            true,
            &mut on,
            t!(
                "Lancer Zveno à l'ouverture de session, fenêtre masquée",
                "Start Zveno at login, with its window hidden"
            ),
        )
        .changed()
            && let Err(e) = crate::autostart::set_in(&dir, on, &crate::autostart::program())
        {
            self.errors.push(tf!(
                "Lancement automatique non modifié : {e}",
                "Automatic start not changed: {e}"
            ));
        }
    }
}
