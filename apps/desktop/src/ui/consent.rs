//! B04 · Prévenir les participants : rappel au démarrage d'une capture et message prêt à
//! copier dans le chat de la visio. Zveno n'envoie rien.
use super::{Carnet, theme};
use carnet_core::t;
use eframe::egui::{self, RichText};

/// Préférences : message personnalisé et rappel désactivé.
pub const MESSAGE_KEY: &str = "message_participants";
pub const OFF_KEY: &str = "rappel_participants";

pub fn default_message() -> &'static str {
    t!(
        "Pour info : je prends des notes de cette réunion avec un outil qui transcrit sur mon ordinateur. Dites-le-moi si vous préférez que je l'arrête.",
        "FYI: I am taking notes of this meeting with a tool that transcribes on my computer. Let me know if you would rather I stop it."
    )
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

impl Carnet {
    /// Bandeau sous la barre du haut tant que le rappel n'est pas fermé.
    pub(super) fn consent_banner(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let mut close = false;
        let mut never = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(t!("Prévenez les participants", "Tell the participants")).strong(),
            );
            ui.label(
                RichText::new(self.consent.text())
                    .size(super::theme::SECONDARY)
                    .color(p.muted),
            );
            if ui
                .button(if self.consent.copied {
                    t!("Copié", "Copied")
                } else {
                    t!("Copier le message", "Copy message")
                })
                .clicked()
            {
                ui.ctx().copy_text(self.consent.text().to_owned());
                self.consent.copied = true;
            }
            close = ui.small_button(t!("Fermer", "Close")).clicked();
            never = ui
                .small_button(t!("Ne plus rappeler", "Don't remind me again"))
                .clicked();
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
        theme::section(
            ui,
            t!("Prévenir les participants", "Tell the participants"),
            t!(
                "Au démarrage d'une capture, Zveno rappelle d'informer les participants et propose ce message à copier dans le chat de la visio. Il n'envoie rien lui-même.",
                "When a recording starts, Zveno reminds you to tell the participants and offers this message to copy into the meeting chat. It never sends anything itself."
            ),
        );
        let mut on = !self.consent.off;
        if super::theme::checkbox(
            ui,
            true,
            &mut on,
            t!(
                "Rappeler au démarrage d'une capture",
                "Remind me when a recording starts"
            ),
        )
        .changed()
        {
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
