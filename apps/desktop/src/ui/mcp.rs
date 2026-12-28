//! L10 · Accès des agents IA : l'interrupteur des Réglages et le guide d'installation.
use carnet_core::t;
use eframe::egui::{self, RichText};

use super::{Carnet, theme};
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
    let terminal = t!(
        "1. Collez cette commande dans un terminal.",
        "1. Paste this command into a terminal."
    );
    match agent {
        Agent::ClaudeCode => (
            terminal,
            [
                t!("2. Ouvrez Claude Code.", "2. Open Claude Code."),
                t!(
                    "3. Tapez /mcp : « zveno » doit apparaître.",
                    "3. Type /mcp: “zveno” should be listed."
                ),
            ],
        ),
        Agent::ClaudeDesktop => (
            t!(
                "1. Dans Claude, ouvrez Settings → Developer → Edit Config, puis collez ce texte dans claude_desktop_config.json.",
                "1. In Claude, open Settings → Developer → Edit Config, then paste this text into claude_desktop_config.json."
            ),
            [
                t!(
                    "Fichier déjà rempli ? Ajoutez seulement « zveno » dans « mcpServers », sans effacer le reste.",
                    "File not empty? Only add “zveno” inside “mcpServers” and keep the rest."
                ),
                t!(
                    "2. Quittez complètement Claude, puis rouvrez-le.",
                    "2. Quit Claude completely, then open it again."
                ),
            ],
        ),
        Agent::Codex => (
            terminal,
            [
                t!(
                    "2. Ouvrez une nouvelle session Codex.",
                    "2. Open a new Codex session."
                ),
                t!(
                    "3. Tapez /mcp : « zveno » doit apparaître.",
                    "3. Type /mcp: “zveno” should be listed."
                ),
            ],
        ),
        Agent::Hermes => (
            terminal,
            [
                t!(
                    "2. Gardez les quatre outils proposés.",
                    "2. Keep the four tools it offers."
                ),
                t!(
                    "3. Ouvrez une nouvelle session Hermes.",
                    "3. Open a new Hermes session."
                ),
            ],
        ),
    }
}

impl Carnet {
    pub(super) fn mcp_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(
            ui,
            t!("Agents IA", "AI agents"),
            t!(
                "Un agent comme Claude, Codex ou Hermes peut chercher et lire toutes vos notes, vos comptes rendus et vos verbatims, sans rien modifier. Ce qu'il lit peut être envoyé à son fournisseur. Vous pouvez couper l'accès à tout moment.",
                "An agent such as Claude, Codex or Hermes can search and read all your notes, summaries and transcripts, without changing anything. What it reads may be sent to its provider. You can turn access off at any time."
            ),
        );
        let mut on = self.mcp.on;
        if theme::checkbox(
            ui,
            true,
            &mut on,
            t!(
                "Activer le MCP (notes et verbatim)",
                "Enable MCP (notes and transcripts)"
            ),
        )
        .changed()
        {
            self.set_mcp(on);
        }
        if self.mcp.on {
            ui.add_space(6.);
            if ui
                .add(theme::secondary(
                    ui,
                    t!("Installer dans un agent…", "Set up in an agent…"),
                ))
                .clicked()
            {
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
                    ui.label(
                        RichText::new(t!("Installer dans un agent", "Set up in an agent"))
                            .font(theme::title(ui, 22.)),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        open = !ui.small_button(t!("Fermer", "Close")).clicked();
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
                    t!("Copié", "Copied")
                } else {
                    t!("Copier", "Copy")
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
                theme::muted(
                    ui,
                    t!(
                        "Essayez : « Résume ma dernière réunion dans Zveno. »",
                        "Try: “Summarize my last meeting in Zveno.”"
                    ),
                    theme::SECONDARY,
                );
            });
        if !open || modal.should_close() {
            self.mcp.guide = None;
        }
    }
}
