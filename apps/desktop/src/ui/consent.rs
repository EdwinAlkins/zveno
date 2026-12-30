//! B04 · Prévenir les participants : rappel au démarrage d'une capture et message prêt à
//! copier dans le chat de la visio. Zveno n'envoie rien.
use super::{Zveno, theme};
use crate::i18n::tr;
use eframe::egui::{self, RichText};

/// Préférences : message personnalisé et rappel désactivé.
pub const MESSAGE_KEY: &str = "message_participants";
pub const OFF_KEY: &str = "rappel_participants";

pub fn default_message() -> &'static str {
    tr!("consent-message")
}

#[derive(Default)]
pub struct Consent {
    /// Message réglé, vide pour le message par défaut.
    pub message: String,
    pub off: bool,
    /// Rappel affiché pour la capture en cours.
    pub showing: bool,
    pub(super) copied: bool,
}

impl Consent {
    pub fn text(&self) -> &str {
        if self.message.trim().is_empty() {
            default_message()
        } else {
            self.message.trim()
        }
    }

    /// Appelé au démarrage d'une capture.
    pub fn started(&mut self) {
        self.showing = !self.off;
        self.copied = false;
    }
}

impl Zveno {
    /// Bandeau sous la barre du haut tant que le rappel n'est pas fermé.
    pub(super) fn consent_banner(&mut self, ui: &mut egui::Ui) {
        let mut close = false;
        let mut never = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr!("consent-now")).strong());
            theme::muted(ui, self.consent.text(), theme::SECONDARY);
            if ui
                .button(if self.consent.copied {
                    tr!("copied")
                } else {
                    tr!("consent-copy")
                })
                .clicked()
            {
                ui.ctx().copy_text(self.consent.text().to_owned());
                self.consent.copied = true;
            }
            close = ui.small_button(tr!("close")).clicked();
            never = ui.small_button(tr!("consent-stop-reminding")).clicked();
        });
        if close || never {
            self.consent.showing = false;
        }
        if never {
            self.consent.off = true;
            self.save_preference(OFF_KEY, "non");
        }
    }

    /// Réglages du message et du rappel.
    pub(super) fn consent_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, tr!("consent-title"), tr!("consent-help"));
        let mut on = !self.consent.off;
        if super::theme::checkbox(ui, true, &mut on, tr!("consent-remind")).changed() {
            self.consent.off = !on;
            self.save_preference(OFF_KEY, if on { "oui" } else { "non" });
        }
        let response = ui.add(
            egui::TextEdit::multiline(&mut self.consent.message)
                .hint_text(default_message())
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        if response.lost_focus() {
            let message = self.consent.message.trim().to_owned();
            self.save_preference(MESSAGE_KEY, &message);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_par_defaut_et_rappel_coupe() {
        let mut c = Consent::default();
        assert_eq!(c.text(), default_message());
        c.message = "  Je note avec un outil local.  ".into();
        assert_eq!(c.text(), "Je note avec un outil local.");
        c.started();
        assert!(c.showing);
        c.off = true;
        c.started();
        assert!(!c.showing);
    }
}
