//! Rubrique Audio des Réglages, accessible même sans note. L'inventaire n'ouvre aucun flux.
use super::{
    icons::{self, Icon},
    theme,
};
use crate::capture::{
    meter::{Meter, Reading},
    sources::{self, Inventory, InventoryError, Kind, Source},
};
use carnet_core::{t, tf};
use eframe::egui::{self, Color32, RichText, Stroke, vec2};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(super) struct Devices {
    pub visible: bool,
    inventory: Option<Inventory>,
    pending: Option<Receiver<Result<Inventory, InventoryError>>>,
    meter: Option<Meter>,
    error: Option<&'static str>,
    /// Afficher aussi les appareils où rien n'est branché (prises HDMI vides, casque absent).
    all: bool,
}

impl Devices {
    pub fn open(&mut self) {
        self.visible = true;
        self.refresh();
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.pending = None;
        self.inventory = None;
        self.stop();
    }

    pub fn shutdown(&mut self) {
        self.close();
        if let Some(meter) = self.meter.take() {
            let _ = meter.join();
        }
    }

    pub fn busy(&self) -> bool {
        self.meter.is_some()
    }

    pub fn stop(&mut self) {
        if let Some(m) = &mut self.meter {
            m.stop();
        }
    }

    fn refresh(&mut self) {
        self.stop();
        self.error = None;
        self.inventory = None;
        let (send, receive) = mpsc::sync_channel(1);
        self.pending = Some(receive);
        std::thread::spawn(move || {
            let _ = send.send(sources::probe());
        });
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok(Ok(inventory)) => {
                    self.inventory = Some(inventory);
                    self.pending = None;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(60)),
                _ => {
                    self.error = Some(t!(
                        "Périphériques indisponibles. Vérifiez le service audio et pactl, puis actualisez.",
                        "Devices unavailable. Check the audio service and pactl, then refresh."
                    ));
                    self.pending = None;
                }
            }
        }
        if self.meter.as_ref().is_some_and(Meter::finished) {
            let meter = self.meter.take().unwrap();
            let stopped = meter.stopping();
            let result = meter.join();
            if !stopped {
                self.error = result.err();
            }
        }
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, available: bool) {
        let p = theme::palette(ui.ctx());
        let small = ui.available_width() < 370.;
        let title = RichText::new(t!("Appareils audio", "Audio devices"))
            .font(theme::title(ui, if small { 20. } else { 24. }));
        if small {
            ui.label(title.clone());
        }
        ui.horizontal(|ui| {
            if !small {
                ui.label(title);
            }
            theme::help(
                ui,
                t!(
                    "Testez un appareil à la fois. Seul le niveau sonore est affiché, sans enregistrement ni transcription.",
                    "Test one device at a time. Only the sound level is shown, with no recording or transcription."
                ),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled(
                        self.pending.is_none(),
                        egui::Button::new(t!("Actualiser", "Refresh"))
                            .fill(p.surface)
                            .stroke(Stroke::new(1., p.rule))
                            .corner_radius(17.),
                    )
                    .clicked()
                {
                    self.refresh();
                    ui.ctx().request_repaint();
                }
            });
        });
        ui.add_space(5.);
        if !available {
            ui.colored_label(
                p.signal,
                t!(
                    "Terminez la capture en cours avant de tester un appareil.",
                    "Finish the current recording before testing a device."
                ),
            );
        }
        if let Some(error) = self.error {
            ui.colored_label(p.signal, error);
        }
        if self.pending.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t!("Recherche des périphériques…", "Looking for devices…"));
            });
        }
        let Some(inventory) = &self.inventory else {
            return;
        };
        let mut action = None;
        for output in [false, true] {
            ui.add_space(17.);
            let label = if output {
                t!("Haut-parleurs et casques", "Speakers and headphones")
            } else {
                "Microphones"
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(label).strong().size(17.));
                if output {
                    theme::help(
                        ui,
                        t!(
                            "La jauge mesure le son de toutes les applications sur cette sortie. Pour l’écouter, baissez le volume puis choisissez « Jouer un son ».",
                            "The meter measures the sound of all applications on this output. To hear it, lower the volume, then choose “Play a sound”."
                        ),
                    );
                }
            });
            ui.add_space(3.);
            let (plugged, unplugged) = inventory.listed(output);
            if plugged.is_empty() {
                ui.colored_label(
                    p.muted,
                    if output {
                        t!(
                            "Aucune sortie avec moniteur disponible.",
                            "No output with a monitor available."
                        )
                    } else {
                        t!("Aucun microphone disponible.", "No microphone available.")
                    },
                );
            }
            let shown = if self.all { unplugged.len() } else { 0 };
            for source in plugged.iter().chain(unplugged.iter().take(shown)) {
                let source = *source;
                let current = self.meter.as_ref().filter(|m| m.source == *source);
                let live = current.filter(|m| !m.stopping()).map(Meter::reading);
                let default = inventory.is_default(source);
                if let Some(request) = ui
                    .push_id(source.index, |ui| {
                        device(ui, source, default, live, available && !self.busy())
                    })
                    .inner
                {
                    action = Some((source.clone(), request));
                }
            }
        }
        let hidden = [false, true]
            .iter()
            .map(|m| inventory.listed(*m).1.len())
            .sum::<usize>();
        if hidden > 0 {
            ui.add_space(8.);
            let text = if self.all {
                t!(
                    "Masquer les appareils non branchés",
                    "Hide unplugged devices"
                )
                .to_owned()
            } else if hidden == 1 {
                t!("Afficher 1 appareil non branché", "Show 1 unplugged device").to_owned()
            } else {
                tf!(
                    "Afficher {hidden} appareils non branchés",
                    "Show {hidden} unplugged devices"
                )
            };
            if ui.link(text).clicked() {
                self.all = !self.all;
            }
        }
        if let Some((source, request)) = action {
            match request {
                Action::Start => {
                    self.error = None;
                    self.meter = Some(Meter::start(source));
                }
                Action::Stop => self.stop(),
                Action::Play => {
                    if let Some(m) = &self.meter {
                        m.play();
                    }
                }
            }
            ui.ctx().request_repaint();
        }
    }
}

enum Action {
    Start,
    Stop,
    Play,
}

fn device(
    ui: &mut egui::Ui,
    source: &Source,
    default: bool,
    live: Option<Reading>,
    can_start: bool,
) -> Option<Action> {
    let p = theme::palette(ui.ctx());
    let active = live.is_some();
    let mic = source.kind == Kind::Microphone;
    let mut action = None;
    egui::Frame::new()
        .fill(p.surface)
        .corner_radius(15.)
        .stroke(Stroke::new(1., if active { p.accent } else { p.rule }))
        .inner_margin(egui::Margin::symmetric(16, 13))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(38., 38.), egui::Sense::hover());
                ui.painter().circle_filled(
                    r.center(),
                    19.,
                    if active { p.accent_soft } else { p.side },
                );
                icons::draw(
                    ui.painter(),
                    if mic { Icon::Mic } else { Icon::Speaker },
                    r.center(),
                    20.,
                    if active { p.accent } else { p.ink },
                );
                ui.add_space(3.);
                let details = (ui.available_width() - 104.).max(60.);
                ui.allocate_ui_with_layout(
                    vec2(details, 40.),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 1.;
                        let title = source
                            .description
                            .strip_prefix("Monitor of ")
                            .unwrap_or(&source.description);
                        ui.add(
                            egui::Label::new(RichText::new(title).size(15.).strong()).truncate(),
                        )
                        .on_hover_text(&source.description);
                        let prefix = if default {
                            t!("Par défaut  ·  ", "Default  ·  ")
                        } else {
                            ""
                        };
                        let route = source
                            .active_port
                            .as_deref()
                            .or(source.bus.as_deref())
                            .unwrap_or(if mic {
                                t!("Entrée", "Input")
                            } else {
                                t!("Sortie", "Output")
                            });
                        ui.add(
                            egui::Label::new(
                                RichText::new(tf!(
                                    "{prefix}{route}  ·  n° {}",
                                    "{prefix}{route}  ·  no. {}",
                                    source.index
                                ))
                                .small()
                                .color(p.muted),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&source.name);
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button = if active {
                        egui::Button::new(RichText::new(t!("Arrêter", "Stop")).color(p.paper))
                            .fill(p.accent)
                    } else {
                        egui::Button::new(t!("Tester", "Test"))
                            .fill(p.paper)
                            .stroke(Stroke::new(1., p.rule))
                    };
                    if ui
                        .add_enabled(
                            active || can_start,
                            button.corner_radius(18.).min_size(vec2(82., 32.)),
                        )
                        .clicked()
                    {
                        action = Some(if active { Action::Stop } else { Action::Start });
                    }
                });
            });
            ui.add_space(2.);
            let db = live.and_then(|r| r.db(Instant::now()));
            gauge(ui, db);
            if let Some(level) = live {
                ui.horizontal_wrapped(|ui| {
                    if !level.connected {
                        ui.spinner();
                        ui.small(t!("Connexion…", "Connecting…"));
                    } else {
                        if !mic
                            && ui
                                .add_enabled(
                                    !level.playing,
                                    egui::Button::new(if level.playing {
                                        t!("Lecture…", "Playing…")
                                    } else {
                                        t!("Jouer un son", "Play a sound")
                                    })
                                    .fill(p.accent_soft)
                                    .corner_radius(14.),
                                )
                                .clicked()
                        {
                            action = Some(Action::Play);
                        }
                        let hint = if db.is_none() {
                            t!("En attente du signal…", "Waiting for a signal…")
                        } else if mic {
                            t!(
                                "Parlez pour vérifier le niveau.",
                                "Speak to check the level."
                            )
                        } else {
                            t!("Niveau de la sortie en direct", "Live output level")
                        };
                        ui.label(RichText::new(hint).small().color(p.muted));
                    }
                });
                if let Some(message) = level.tone_error {
                    ui.colored_label(p.signal, message);
                }
            }
        });
    action
}

/// Niveau en segments, de -60 à 0 dBFS.
pub(super) fn bars(ui: &mut egui::Ui, size: egui::Vec2, db: Option<f32>) -> egui::Response {
    let rule = theme::palette(ui.ctx()).rule;
    let (r, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let segments = (size.x / 10.).clamp(8., 56.).floor() as usize;
    let step = size.x / segments as f32;
    let level = ((db.unwrap_or(-60.) + 60.) / 60.).clamp(0., 1.);
    for n in 0..segments {
        let start = n as f32 / segments as f32;
        let color = if start >= level {
            rule
        } else if start >= 0.94 {
            Color32::from_rgb(218, 92, 67)
        } else if start >= 0.80 {
            Color32::from_rgb(226, 168, 50)
        } else {
            Color32::from_rgb(113, 163, 71)
        };
        ui.painter().rect_filled(
            egui::Rect::from_min_size(
                r.min + vec2(n as f32 * step, 3.),
                vec2(step - 2., size.y - 6.),
            ),
            2.,
            color,
        );
    }
    response
}

pub(super) fn gauge(ui: &mut egui::Ui, db: Option<f32>) {
    let p = theme::palette(ui.ctx());
    ui.horizontal(|ui| {
        let width = (ui.available_width() - 90.).max(40.);
        bars(ui, vec2(width, 16.), db);
        let label = match db {
            None => "— dBFS".into(),
            Some(v) if !v.is_finite() => "Silence".into(),
            Some(v) => format!("{v:.0} dBFS"),
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(label)
                    .small()
                    .color(if db.is_some_and(|v| v >= -1.) {
                        p.signal
                    } else {
                        p.muted
                    }),
            );
        });
    });
}

#[cfg(test)]
impl Devices {
    pub(super) fn simulated(index: usize) -> Self {
        let inventory = sources::parse_inventory(
            br#"{"server_name":"test","server_version":"1","default_source_name":"builtin","default_sink_name":"speakers"}"#,
            r#"[{"name":"builtin","index":12,"description":"Microphone intégré","properties":{"device.bus":"Interne"}},
                {"name":"studio","index":14,"description":"Microphone de bureau","properties":{"device.bus":"USB"}},
                {"name":"speakers.monitor","index":21,"description":"Haut-parleurs intégrés","monitor_source":"speakers","properties":{"device.bus":"Interne"}},
                {"name":"headset.monitor","index":24,"description":"Casque de studio","monitor_source":"headset","properties":{"device.bus":"USB"}}]"#.as_bytes()
        ).unwrap();
        Self {
            visible: true,
            meter: Some(Meter::simulated(inventory.sources[index].clone())),
            inventory: Some(inventory),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reglages_visibles_et_son_reserve_aux_sorties_sur_toutes_les_largeurs() {
        for (width, index) in [(1200., 0), (560., 2), (280., 1)] {
            let ctx = egui::Context::default();
            theme::install(&ctx, Some(egui::Theme::Light));
            let mut view = Devices::simulated(index);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width, 1200.),
                )),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| view.show(ui, true));
            let rect = |label: &str| {
                out.shapes.iter().find_map(|s| {
                    let egui::Shape::Text(t) = &s.shape else {
                        return None;
                    };
                    (t.galley.text() == label)
                        .then(|| t.visual_bounding_rect().intersect(s.clip_rect))
                })
            };
            assert!(
                !rect("Appareils audio")
                    .unwrap()
                    .intersects(rect("Actualiser").unwrap())
            );
            assert!(rect("Arrêter").is_some_and(|r| r.is_positive()));
            assert_eq!(rect("Jouer un son").is_some(), index == 2);
            out.drop_without_applying_deltas();
            view.close();
            assert!(view.meter.as_ref().unwrap().stopping());
            view.shutdown();
            assert!(!view.busy());
        }
    }
}
