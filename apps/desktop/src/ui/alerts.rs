//! B03 · Alerter quand la capture n'enregistre plus : lecture de l'état de la capture à
//! chaque passe (fenêtre visible ou masquée), notification pour chaque incident nouveau et
//! bandeau tant qu'il dure. Les règles de détection sont dans `capture::watchdog`.
use std::time::Instant;

use super::{Carnet, theme};
use eframe::egui;

impl Carnet {
    /// B03 · Incidents de capture : notification du bureau pour chaque incident nouveau.
    pub(super) fn watch_capture(&mut self, now: Instant) {
        use crate::capture::watchdog::Reading;
        let status = self.recorder.status();
        let delay = status
            .totals
            .iter()
            .filter(|t| t.speech_pending > 0)
            .filter_map(|t| t.speech_delay)
            .max();
        let reading = Reading {
            phase: status.phase,
            reason: status.reason,
            levels: status.levels,
            waiting: status.waiting,
            missing: status.missing,
            speech_delay: status.transcribing.then_some(delay).flatten(),
            pending: status
                .totals
                .iter()
                .map(|t| t.speech_wait(now))
                .max()
                .unwrap_or_default(),
        };
        for alert in self.watchdog.update(now, &reading) {
            crate::log::warn("alerte.affichee", &[("type", alert.code().into())]);
            crate::notify::desktop(alert.title(), alert.detail(), "dialog-warning-symbolic");
        }
    }

    /// Incidents en cours, pour le bandeau et les essais.
    pub fn capture_alerts(&self) -> &[crate::capture::watchdog::Alert] {
        self.watchdog.active()
    }

    /// Bandeau rouge sous la barre du haut, un incident par ligne.
    pub(super) fn alerts_banner(&mut self, ui: &mut egui::Ui) {
        if self.watchdog.active().is_empty() {
            return;
        }
        let p = theme::palette(ui.ctx());
        let alerts = self.watchdog.active().to_vec();
        theme::banner(ui, "alertes-capture", p.signal.gamma_multiply(0.14), |ui| {
            for alert in alerts {
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new(alert.title()).strong().color(p.signal));
                    ui.label(egui::RichText::new(alert.detail()).size(super::theme::SECONDARY));
                });
            }
        });
    }
}
