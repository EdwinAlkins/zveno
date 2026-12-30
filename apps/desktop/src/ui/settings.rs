//! E01 · Page Réglages, rangée en rubriques : l'utile d'abord (gabarits, assistant, agenda),
//! le technique (appareils audio) en dernier. Chaque rubrique délègue à son module.
use zveno_core::lang::{self, Lang};
use zveno_core::t;

use eframe::egui;

use super::{Zveno, theme};
use crate::storage::Store;

/// Préférence : clé d'une langue, vide pour celle du système.
pub const LANGUAGE_KEY: &str = "langue";

/// Langue au lancement. Un carnet déjà rempli avant l'arrivée de ce choix reste en français ;
/// un nouveau suit le système. La décision est retenue pour que des notes écrites ensuite ne
/// la changent pas.
pub fn initial_language(store: &mut Store, has_notes: bool) -> Lang {
    let key = match store.preference(LANGUAGE_KEY) {
        Ok(Some(key)) => key,
        Ok(None) => {
            let key = if has_notes { Lang::Fr.key() } else { "" };
            // Un échec d'écriture sera retenté au prochain lancement.
            let _ = store.set_preference(LANGUAGE_KEY, key);
            key.into()
        }
        Err(_) => String::new(),
    };
    Lang::from_key(&key).unwrap_or_else(Lang::system)
}

/// Rubriques de la page Réglages, dans l'ordre d'affichage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SettingsTab {
    #[default]
    General,
    Assistant,
    Agenda,
    Privacy,
    Audio,
}

impl SettingsTab {
    pub const ALL: [Self; 5] = [
        Self::General,
        Self::Assistant,
        Self::Agenda,
        Self::Privacy,
        Self::Audio,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::General => t!("Général", "General"),
            Self::Assistant => t!("Assistant IA", "AI assistant"),
            Self::Agenda => t!("Agenda", "Calendar"),
            Self::Privacy => t!("Confidentialité", "Privacy"),
            Self::Audio => "Audio",
        }
    }
}

impl Zveno {
    /// Rubrique affichée (essais et captures).
    pub(super) fn settings_tab(&self) -> SettingsTab {
        self.settings_tab
    }

    pub fn set_settings_tab(&mut self, tab: SettingsTab) {
        if tab != self.settings_tab && self.settings_tab == SettingsTab::Audio {
            // Quitter la rubrique Audio coupe le test de niveau en cours.
            self.devices.stop();
        }
        self.settings_tab = tab;
    }

    /// Ouvre la page Réglages sur une rubrique (depuis un lien « Régler l'assistant… »).
    pub(super) fn open_settings(&mut self, tab: SettingsTab) {
        self.set_settings_tab(tab);
        if !self.devices.visible {
            self.settings();
        }
    }

    /// Interface et réponses de l'IA. Effet immédiat, sans toucher aux notes existantes.
    fn language_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(
            ui,
            t!("Langue de l’application", "Application language"),
            t!(
                "Pour l’interface et les réponses de l’IA. Vos notes existantes ne sont pas traduites. La langue parlée en réunion se choisit dans Audio.",
                "For the interface and AI answers. Your existing notes are not translated. Choose the language spoken in meetings under Audio."
            ),
        );
        let mut chosen = self.language;
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut chosen, None, t!("Système", "System"));
            for lang in Lang::ALL {
                ui.selectable_value(&mut chosen, Some(lang), lang.name());
            }
        });
        if chosen != self.language {
            self.set_language(chosen);
            ui.ctx().request_repaint();
        }
    }

    /// `None` suit la langue du système.
    pub fn set_language(&mut self, choice: Option<Lang>) {
        self.language = choice;
        lang::set(choice.unwrap_or_else(Lang::system));
        self.save_preference(LANGUAGE_KEY, choice.map_or("", Lang::key));
        // La langue parlée jamais choisie suit celle de l'application.
        if self.speech_lang_pref.is_none()
            && let Some(config) = &mut self.transcription.config
        {
            config.english = lang::lang() == Lang::En;
        }
    }

    pub(super) fn settings_page(&mut self, ui: &mut egui::Ui, audio_available: bool) {
        let small = ui.available_width() < 370.;
        ui.label(
            egui::RichText::new(t!("Réglages", "Settings"))
                .font(theme::title(ui, if small { 24. } else { 31. })),
        );
        ui.add_space(10.);
        let mut chosen = self.settings_tab;
        ui.horizontal_wrapped(|ui| {
            for tab in SettingsTab::ALL {
                ui.selectable_value(&mut chosen, tab, tab.label());
            }
        });
        self.set_settings_tab(chosen);
        ui.add_space(18.);
        let gap = 24.;
        match self.settings_tab {
            SettingsTab::General => {
                self.language_settings(ui);
                ui.add_space(gap);
                self.appearance_settings(ui);
                ui.add_space(gap);
                self.template_settings(ui);
                if self.keep_in_background {
                    ui.add_space(gap);
                    self.autostart_settings(ui);
                }
                ui.add_space(gap);
                self.update_settings(ui);
                ui.add_space(gap);
                self.diagnostics_settings(ui);
            }
            SettingsTab::Assistant => {
                self.acceleration_settings(ui);
                ui.add_space(gap);
                self.live_settings(ui);
                ui.add_space(gap);
                self.remote_settings(ui);
                ui.add_space(gap);
                self.mcp_settings(ui);
            }
            SettingsTab::Agenda => self.agenda_settings(ui),
            SettingsTab::Privacy => self.consent_settings(ui),
            SettingsTab::Audio => {
                self.transcription_settings(ui);
                ui.add_space(gap);
                self.devices.show(ui, audio_available);
            }
        }
    }
}
