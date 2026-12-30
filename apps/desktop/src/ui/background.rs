//! B01 · Vie en arrière-plan : réglage du lancement à l'ouverture de session. Le fichier
//! XDG autostart est écrit ou retiré par `crate::autostart`, seulement sur un clic.
use super::{Zveno, theme};
use crate::i18n::tr;
use eframe::egui;

impl Zveno {
    /// B01 · Lancement à l'ouverture de session, en arrière-plan.
    pub(super) fn autostart_settings(&mut self, ui: &mut egui::Ui) {
        let Some(dir) = crate::autostart::dir() else {
            return;
        };
        theme::section(ui, tr!("autostart-title"), tr!("autostart-help"));
        let mut on = crate::autostart::enabled_in(&dir);
        if super::theme::checkbox(ui, true, &mut on, tr!("autostart-enable")).changed()
            && let Err(e) = crate::autostart::set_in(&dir, on, &crate::autostart::program())
        {
            self.errors
                .push(tr!("autostart-failed", error = e.to_string()));
        }
    }
}
