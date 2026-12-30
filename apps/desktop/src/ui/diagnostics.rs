//! C22 · Journal technique vu par la personne : niveau, export et effacement.
//! Le contenu et ses garanties sont dans `crate::log`.
use crate::i18n::tr;
use std::time::{Duration, Instant};

use super::{Zveno, theme};
use crate::log::{self, Detail, Every};
use eframe::egui;
use zveno_core::capture::Phase;

/// Une image plus longue se remarque à l'œil.
const SLOW_FRAME: Duration = Duration::from_millis(100);

pub(super) struct State {
    message: Option<String>,
    confirm_erase: bool,
    size: (Option<Instant>, u64),
    slow: Every,
    view: &'static str,
}

impl Default for State {
    fn default() -> Self {
        Self {
            message: None,
            confirm_erase: false,
            size: (None, 0),
            slow: Every::new(Duration::from_secs(10)),
            view: "",
        }
    }
}

/// Erreurs montrées à la personne. Le journal n'en garde que le lieu dans le code : le
/// message peut citer un titre ou un chemin.
#[derive(Default)]
pub(super) struct Errors(Vec<String>);

impl Errors {
    #[track_caller]
    pub fn push(&mut self, message: String) {
        let at = std::panic::Location::caller();
        log::error(
            "interface.erreur_affichee",
            &[("fichier", at.file().into()), ("ligne", at.line().into())],
        );
        self.0.push(message);
    }
}

impl std::ops::Deref for Errors {
    type Target = [String];
    fn deref(&self) -> &[String] {
        &self.0
    }
}

fn weight(bytes: u64) -> String {
    if bytes < 1_000_000 {
        tr!("size-kilobytes", size = bytes.div_ceil(1000))
    } else {
        tr!("size-megabytes", size = bytes.div_ceil(1_000_000))
    }
}

impl Zveno {
    fn view_code(&self) -> &'static str {
        use super::settings::SettingsTab;
        if self.devices.visible {
            return match self.settings_tab {
                SettingsTab::General => "reglages_general",
                SettingsTab::Assistant => "reglages_assistant",
                SettingsTab::Agenda => "reglages_agenda",
                SettingsTab::Privacy => "reglages_confidentialite",
                SettingsTab::Audio => "reglages_audio",
            };
        }
        if self.library && self.calendar.open {
            "agenda"
        } else if self.library {
            "notes"
        } else if self.open.is_none() {
            "accueil"
        } else if self.show_verbatim {
            "note_et_verbatim"
        } else if self.show_preview {
            "note_en_lecture"
        } else {
            "note"
        }
    }

    /// Fin d'image : lenteur et changement de vue.
    pub(super) fn trace_frame(&mut self, start: Instant) {
        let took = start.elapsed();
        let view = self.view_code();
        // La première image charge les polices.
        let first = self.diagnostics.view.is_empty();
        if took >= SLOW_FRAME && !first && self.diagnostics.slow.due() {
            log::warn(
                "interface.lente",
                &[("vue", view.into()), ("duree", took.into())],
            );
        }
        if view != self.diagnostics.view {
            log::debug("interface.vue", &[("vue", view.into())]);
            self.diagnostics.view = view;
        }
    }

    pub(super) fn diagnostics_settings(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        theme::section(ui, tr!("log-title"), tr!("log-help"));
        if log::dir().is_none() {
            ui.colored_label(p.signal, tr!("log-unavailable"));
            return;
        }
        let mut detail = log::detail();
        ui.horizontal(|ui| {
            ui.label(tr!("log-detail"));
            for choice in Detail::ALL {
                ui.selectable_value(&mut detail, choice, choice.label());
            }
        });
        if detail != log::detail() && log::set_detail(detail).is_err() {
            self.diagnostics.message = Some(tr!("log-detail-not-saved").into());
        }
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add(theme::primary(ui, tr!("log-export")))
                .on_hover_text(tr!("log-export-help"))
                .clicked()
            {
                self.export_diagnostics();
            }
            if self.diagnostics.confirm_erase {
                if ui
                    .add(theme::secondary(ui, tr!("log-erase-confirm")))
                    .clicked()
                {
                    self.diagnostics.confirm_erase = false;
                    self.diagnostics.size.0 = None;
                    self.diagnostics.message = Some(match log::erase() {
                        Ok(()) => tr!("log-erased").into(),
                        Err(_) => tr!("log-erase-failed").into(),
                    });
                }
                if ui.add(theme::secondary(ui, tr!("keep"))).clicked() {
                    self.diagnostics.confirm_erase = false;
                }
            } else if ui.add(theme::secondary(ui, tr!("log-erase"))).clicked() {
                self.diagnostics.confirm_erase = true;
            }
        });
        if let Some(message) = &self.diagnostics.message {
            ui.label(message);
        }
        // Une lecture du dossier par seconde au plus, pas à chaque image.
        let (read, size) = &mut self.diagnostics.size;
        if read.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            *size = log::size();
            *read = Some(Instant::now());
        }
        theme::muted(
            ui,
            tr!(
                "log-kept",
                size = weight(*size),
                days = log::KEPT_DAYS,
                limit = weight(log::KEPT_BYTES)
            ),
            theme::SMALL,
        );
    }

    fn export_diagnostics(&mut self) {
        let status = self.recorder.status();
        let state = [
            ("notes", self.entries.len().into()),
            ("moteur_parole", self.transcription.config.is_some().into()),
            ("moteur_synthese", self.local.is_some().into()),
            ("agenda", self.agenda.is_some().into()),
            ("capture", (status.phase != Phase::Idle).into()),
            ("niveau", log::detail().label().into()),
        ];
        let dir = std::path::PathBuf::from(super::export::default_export_dir());
        self.diagnostics.message = Some(match log::export(&dir, &state) {
            Ok(path) => tr!("log-exported", path = path.display().to_string()),
            Err(_) => tr!("log-export-failed").into(),
        });
    }
}
