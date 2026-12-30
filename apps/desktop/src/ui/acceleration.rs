//! Accélération matérielle des moteurs locaux : choix de l'utilisateur, avec une estimation
//! mesurée sur ce poste pour savoir si la carte graphique aide vraiment.
use crate::i18n::tr;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use super::{Zveno, theme};
use crate::inference::{LocalTransport, Speed, measure_speed};
use eframe::egui::{self, RichText};

/// Clé de préférence : « gpu » ou « cpu ».
pub const KEY: &str = "acceleration";

#[derive(Default)]
pub struct State {
    job: Option<Receiver<Option<Speed>>>,
    /// `Some(None)` : mesure impossible.
    result: Option<Option<Speed>>,
}

impl State {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// Bouton « Estimer le gain », attente puis conseil. `measure` compare les deux moteurs
    /// hors du fil d'affichage.
    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        enabled: bool,
        hint: &str,
        measure: impl FnOnce() -> Option<Speed> + Send + 'static,
    ) {
        match self.job.as_ref().map(Receiver::try_recv) {
            Some(Ok(result)) => {
                self.job = None;
                self.result = Some(result);
            }
            // Mesure interrompue par un plantage : ne pas attendre indéfiniment.
            Some(Err(TryRecvError::Disconnected)) => {
                self.job = None;
                self.result = Some(None);
            }
            _ => {}
        }
        let busy = self.busy();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    enabled && !busy,
                    theme::secondary(ui, tr!("speed-estimate")),
                )
                .on_hover_text(hint)
                .clicked()
            {
                let (send, receive) = channel();
                if std::thread::Builder::new()
                    .name("acceleration".into())
                    .spawn(move || {
                        let _ = send.send(measure());
                    })
                    .is_ok()
                {
                    self.result = None;
                    self.job = Some(receive);
                }
            }
            if busy {
                ui.spinner();
                theme::muted(ui, tr!("speed-measuring"), theme::SECONDARY);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
        });
        match &self.result {
            Some(Some(speed)) => {
                ui.label(RichText::new(verdict(speed)).size(theme::SECONDARY));
            }
            Some(None) => {
                ui.colored_label(theme::palette(ui.ctx()).signal, tr!("speed-failed"));
            }
            None => {}
        }
    }
}

/// Secondes avec une décimale, virgule en français.
fn decimal(x: f64) -> String {
    format!("{x:.1}").replace('.', tr!("decimal-separator"))
}

/// Phrase d'estimation lisible.
pub fn verdict(speed: &Speed) -> String {
    let (cpu, gpu) = (speed.cpu.as_secs_f64(), speed.gpu.as_secs_f64());
    let line = tr!("speed-result", cpu = decimal(cpu), gpu = decimal(gpu));
    if speed.worth_it() {
        tr!(
            "speed-gpu-faster",
            line = line,
            times = decimal(cpu / gpu.max(0.001))
        )
    } else {
        tr!("speed-gpu-slower", line = line)
    }
}

impl Zveno {
    pub(super) fn acceleration_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, tr!("local-summaries"), "");
        if !self.model_setup(ui) {
            return;
        }
        let Some(local) = self.local.clone() else {
            return;
        };
        ui.add_space(6.);
        let config = local.config().clone();
        let available = config.gpu_program.is_some() || config.gpu;
        let mut gpu = config.gpu;
        let busy = self.acceleration.busy();
        let changed = ui
            .add_enabled(
                available && !busy,
                egui::Checkbox::new(&mut gpu, tr!("use-gpu")),
            )
            .on_disabled_hover_text(if available {
                tr!("speed-estimating")
            } else {
                tr!("gpu-engine-missing")
            })
            .changed();
        if changed {
            self.local = Some(std::sync::Arc::new(LocalTransport::new(
                crate::inference::LocalConfig {
                    gpu,
                    ..config.clone()
                },
            )));
            let value = if gpu { "gpu" } else { "cpu" };
            self.acceleration_pref = Some(value.into());
            self.save_preference(KEY, value);
        }
        self.acceleration
            .show(ui, available, tr!("speed-summary-help"), move || {
                measure_speed(&config).ok()
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn estimation_lisible() {
        let slow = Speed {
            cpu: Duration::from_millis(10_300),
            gpu: Duration::from_millis(11_100),
        };
        assert_eq!(
            verdict(&slow),
            "Processeur : 10,3 s · carte graphique : 11,1 s. Sur ce poste, la carte graphique n’accélère pas : gardez le processeur."
        );
        let fast = Speed {
            cpu: Duration::from_secs(12),
            gpu: Duration::from_secs(4),
        };
        assert!(fast.worth_it());
        assert!(verdict(&fast).contains("environ 3,0 fois plus rapide : activez-la."));
    }

    #[test]
    fn estimation_lancee_au_clic_seulement_si_permise() {
        use crate::testing::screen;
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let speed = Speed {
            cpu: Duration::from_secs(12),
            gpu: Duration::from_secs(3),
        };
        let frame = |state: &mut State, enabled, measured, events| {
            let out = ctx.run_ui(screen(700., 400., events), |ui| {
                state.show(ui, enabled, "", move || measured);
            });
            let mut texts = Vec::new();
            for s in &out.shapes {
                if let egui::Shape::Text(t) = &s.shape {
                    let center = t.visual_bounding_rect().center();
                    texts.push((t.galley.text().to_owned(), center));
                }
            }
            out.drop_without_applying_deltas();
            texts
        };
        let click = |state: &mut State, enabled, measured| {
            let seen = frame(state, enabled, measured, vec![]);
            let pos = seen.iter().find(|(t, _)| t == "Estimer le gain").unwrap().1;
            for pressed in [true, false] {
                let button = egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                let events = vec![egui::Event::PointerMoved(pos), button];
                frame(state, enabled, measured, events);
            }
        };
        let mut state = State::default();
        click(&mut state, false, Some(speed));
        assert!(!state.busy() && state.result.is_none());
        for (measured, expected) in [
            (Some(speed), "4,0 fois plus rapide : activez-la."),
            (None, "Mesure impossible"),
        ] {
            click(&mut state, true, measured);
            let limit = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                let seen = frame(&mut state, true, measured, vec![]);
                if !state.busy() {
                    assert!(seen.iter().any(|(t, _)| t.contains(expected)), "{seen:?}");
                    break;
                }
                assert!(std::time::Instant::now() < limit);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
