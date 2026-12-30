//! L10 · Accès des agents IA : l'interrupteur des Réglages et le guide d'installation.
use crate::i18n::tr;
use eframe::egui::{self, RichText};

use super::{Zveno, theme};
use crate::mcp::{
    KEY,
    install::{Agent, Launch},
};

struct Guide {
    agent: Agent,
    launch: Launch,
    copied: bool,
}

#[derive(Default)]
pub(super) struct State {
    on: bool,
    /// Valeur confirmée par la base : elle seule décide de ce qu'un agent peut lire.
    saved: bool,
    guide: Option<Guide>,
}

impl State {
    pub(super) fn new(on: bool) -> Self {
        Self {
            on,
            saved: on,
            guide: None,
        }
    }
}

/// Étape avant le texte à coller, puis les suivantes.
fn steps(agent: Agent) -> (&'static str, [&'static str; 2]) {
    let terminal = tr!("agents-paste-command");
    match agent {
        Agent::ClaudeCode => (
            terminal,
            [tr!("agents-claude-code-open"), tr!("agents-check")],
        ),
        Agent::ClaudeDesktop => (
            tr!("agents-claude-paste"),
            [tr!("agents-claude-merge"), tr!("agents-claude-restart")],
        ),
        Agent::Codex => (terminal, [tr!("agents-codex-open"), tr!("agents-check")]),
        Agent::Hermes => (
            terminal,
            [tr!("agents-hermes-tools"), tr!("agents-hermes-open")],
        ),
    }
}

impl Zveno {
    pub(super) fn mcp_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, tr!("agents-title"), tr!("agents-help"));
        let mut on = self.mcp.on;
        if theme::checkbox(ui, true, &mut on, tr!("agents-enable")).changed() {
            self.set_mcp(on);
        }
        if self.mcp.on {
            ui.add_space(6.);
            if ui.add(theme::secondary(ui, tr!("agents-set-up"))).clicked() {
                self.open_mcp_guide(Agent::ClaudeCode);
            }
        }
    }

    pub fn set_mcp(&mut self, on: bool) {
        self.mcp.on = on;
        let request = super::Request::SavePreference {
            key: KEY.into(),
            value: if on { "oui" } else { "non" }.into(),
        };
        if let Err(e) = self.send(request) {
            self.mcp.on = self.mcp.saved;
            self.errors.push(e);
        }
    }

    /// Un échec d'écriture rend à la case la valeur réellement appliquée.
    pub(super) fn mcp_saved(&mut self, ok: bool) {
        if ok {
            self.mcp.saved = self.mcp.on;
        } else {
            self.mcp.on = self.mcp.saved;
        }
    }

    pub fn open_mcp_guide(&mut self, agent: Agent) {
        self.mcp.guide = Some(Guide {
            agent,
            launch: Launch::current(self.data_dir.as_deref()),
            copied: false,
        });
    }

    pub(super) fn mcp_guide(&mut self, ctx: &egui::Context) {
        let Some(guide) = &mut self.mcp.guide else {
            return;
        };
        let p = theme::palette(ctx);
        let mut open = true;
        let modal = egui::Modal::new(egui::Id::unique("guide-mcp"))
            .frame(
                egui::Frame::new()
                    .fill(p.paper)
                    .stroke(egui::Stroke::new(1., p.rule))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(ui.ctx().content_rect().width().clamp(320., 600.) - 40.);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr!("agents-set-up-title")).font(theme::title(ui, 22.)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        open = !ui.small_button(tr!("close")).clicked();
                    });
                });
                ui.add_space(8.);
                let before = guide.agent;
                ui.horizontal_wrapped(|ui| {
                    for agent in Agent::ALL {
                        ui.selectable_value(&mut guide.agent, agent, agent.label());
                    }
                });
                guide.copied &= guide.agent == before;
                ui.add_space(12.);
                let code = guide.launch.text(guide.agent);
                let (first, rest) = steps(guide.agent);
                ui.label(first);
                ui.add_space(6.);
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1., p.rule))
                    .corner_radius(8)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.add(egui::Label::new(RichText::new(&code).monospace()).wrap());
                    });
                ui.add_space(6.);
                let copy = if guide.copied {
                    tr!("copied")
                } else {
                    tr!("copy")
                };
                if ui.add(theme::primary(ui, copy)).clicked() {
                    ui.ctx().copy_text(code);
                    guide.copied = true;
                }
                ui.add_space(10.);
                for step in rest {
                    ui.label(step);
                    ui.add_space(4.);
                }
                ui.add_space(8.);
                theme::muted(ui, tr!("agents-try"), theme::SECONDARY);
            });
        if !open || modal.should_close() {
            self.mcp.guide = None;
        }
    }
}
