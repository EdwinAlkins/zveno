//! Accélération matérielle du moteur local : choix de l'utilisateur, avec une estimation
//! mesurée sur ce poste pour savoir si la carte graphique aide vraiment.
use carnet_core::{t, tf};
use std::sync::mpsc::{Receiver, channel};

use super::{Carnet, theme};
use crate::inference::{LocalTransport, Speed, TransportError, measure_speed};
use eframe::egui::{self, RichText};

/// Clé de préférence : « gpu » ou « cpu ».
pub const KEY: &str = "acceleration";

#[derive(Default)]
pub struct State {
    job: Option<Receiver<Result<Speed, TransportError>>>,
    result: Option<Result<Speed, TransportError>>,
}

/// Secondes avec une décimale et une virgule.
fn fr(x: f64) -> String {
    format!("{x:.1}").replace('.', ",")
}

/// Phrase d'estimation lisible.
pub fn verdict(speed: &Speed) -> String {
    let (cpu, gpu) = (speed.cpu.as_secs_f64(), speed.gpu.as_secs_f64());
    let line = tf!(
        "Processeur : {} s · carte graphique : {} s.",
        "Processor: {} s · graphics card: {} s.",
        fr(cpu),
        fr(gpu)
    );
    if speed.worth_it() {
        tf!(
            "{line} La carte graphique est environ {} fois plus rapide : activez-la.",
            "{line} The graphics card is about {} times faster: turn it on.",
            fr(cpu / gpu.max(0.001))
        )
    } else {
        tf!(
            "{line} Sur ce poste, la carte graphique n’accélère pas : gardez le processeur.",
            "{line} On this computer the graphics card is not faster: keep using the processor."
        )
    }
}

impl Carnet {
    pub(super) fn acceleration_settings(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        theme::section(ui, t!("Synthèse locale", "Local summaries"), "");
        if !self.model_setup(ui) {
            return;
        }
        let Some(local) = self.local.clone() else {
            return;
        };
        ui.add_space(6.);
        if let Some(job) = &self.acceleration.job
            && let Ok(result) = job.try_recv()
        {
            self.acceleration.job = None;
            self.acceleration.result = Some(result);
        }
        let config = local.config().clone();
        let available = config.gpu_program.is_some() || config.gpu;
        let mut gpu = config.gpu;
        let busy = self.acceleration.job.is_some();
        let changed = ui
            .add_enabled(
                available && !busy,
                egui::Checkbox::new(
                    &mut gpu,
                    t!(
                        "Utiliser la carte graphique (Vulkan)",
                        "Use the graphics card (Vulkan)"
                    ),
                ),
            )
            .on_disabled_hover_text(if available {
                t!("Estimation en cours…", "Estimating…")
            } else {
                t!(
                    "Moteur Vulkan absent : voir le README pour le compiler.",
                    "Vulkan engine missing: see the README to build it."
                )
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
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    available && !busy,
                    super::theme::secondary(ui, t!("Estimer le gain", "Estimate the gain")),
                )
                .on_hover_text(t!(
                    "Pose une même question fictive aux deux moteurs (environ 30 s).",
                    "Asks both engines the same fictional question (about 30 s)."
                ))
                .clicked()
            {
                let (send, receive) = channel();
                let config = config.clone();
                if std::thread::Builder::new()
                    .name("acceleration".into())
                    .spawn(move || {
                        let _ = send.send(measure_speed(&config));
                    })
                    .is_ok()
                {
                    self.acceleration.result = None;
                    self.acceleration.job = Some(receive);
                }
            }
            if busy {
                ui.spinner();
                ui.label(
                    RichText::new(t!(
                        "Mesure en cours, environ 30 s…",
                        "Measuring, about 30 s…"
                    ))
                    .size(super::theme::SECONDARY)
                    .color(p.muted),
                );
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
        });
        match &self.acceleration.result {
            Some(Ok(speed)) => {
                ui.label(RichText::new(verdict(speed)).size(super::theme::SECONDARY));
            }
            Some(Err(_)) => {
                ui.colored_label(
                    p.signal,
                    t!(
                        "Mesure impossible : moteur indisponible.",
                        "Could not measure: engine unavailable."
                    ),
                );
            }
            None => {}
        }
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
}
