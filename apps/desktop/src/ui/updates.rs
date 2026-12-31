//! Annonce d'une nouvelle version : bandeau discret, nouveautés et réglage. La lecture se
//! fait dans un fil à part, au démarrage puis une fois par jour.
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, SystemTime};

use eframe::egui::{self, RichText};
use zveno_i18n::tr;

use super::preview::{self, Line};
use super::{Zveno, theme};
use crate::updates::{COMMAND, Release, UpdateError, Version, newer};

/// Préférences : vérification coupée, et version écartée par « Plus tard ».
pub const KEY: &str = "mises_a_jour";
pub const LATER_KEY: &str = "mise_a_jour_plus_tard";
/// Heure réelle : la veille du PC compte.
const PERIOD: Duration = Duration::from_secs(24 * 3600);

type Answer = Result<Vec<Release>, UpdateError>;

#[derive(Default)]
pub struct Updates {
    pub(super) off: bool,
    pub(super) later: Option<Version>,
    /// Absent dans les essais : aucune requête ne part.
    fetch: Option<fn() -> Answer>,
    /// La commande `apt` convient à cette installation.
    packaged: bool,
    checked: Option<SystemTime>,
    pending: Option<Receiver<Answer>>,
    last: Option<Result<(), UpdateError>>,
    found: Vec<Release>,
    notes: bool,
    copied: bool,
}

impl Updates {
    pub(super) fn new(off: bool, later: Option<Version>) -> Self {
        Self {
            off,
            later,
            ..Default::default()
        }
    }

    fn start(&mut self, ctx: Option<egui::Context>) {
        let Some(fetch) = self.fetch.filter(|_| self.pending.is_none()) else {
            return;
        };
        self.checked = Some(SystemTime::now());
        let (tx, rx) = channel();
        let started = std::thread::Builder::new()
            .name("mises-a-jour".into())
            .spawn(move || {
                let _ = tx.send(fetch());
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        if started.is_ok() {
            self.pending = Some(rx);
        }
    }

    fn receive(&mut self, answer: Answer) {
        let result = answer.map(|releases| self.found = newer(releases, Version::installed()));
        crate::log::info(
            "maj.verifiee",
            &[
                ("resultat", result.err().map_or("lue", |e| e.code()).into()),
                ("plus_recentes", self.found.len().into()),
            ],
        );
        self.last = Some(result);
    }

    fn latest(&self) -> Option<Version> {
        self.found.first().map(|r| r.version)
    }
}

impl Zveno {
    /// Active la vérification. `fetch` lit la liste des versions.
    pub fn attach_updates(&mut self, fetch: fn() -> Answer, packaged: bool) {
        self.updates.fetch = Some(fetch);
        self.updates.packaged = packaged;
    }

    pub(super) fn updates_tick(&mut self) {
        let state = &mut self.updates;
        match state.pending.as_ref().map(Receiver::try_recv) {
            Some(Ok(answer)) => {
                state.pending = None;
                state.receive(answer);
            }
            Some(Err(TryRecvError::Disconnected)) => state.pending = None,
            Some(Err(TryRecvError::Empty)) | None => {}
        }
        // Une horloge reculée rend une erreur : vérifier de nouveau.
        let due = state.checked.is_none_or(|at| {
            at.elapsed().is_ok_and(|past| past >= PERIOD) || at.elapsed().is_err()
        });
        if due && !state.off {
            state.start(self.repaint.clone());
        }
    }

    /// Jamais pendant un enregistrement, sa transcription finale ou une dictée.
    fn update_announced(&self) -> bool {
        let latest = self.updates.latest();
        !self.updates.off
            && latest.is_some()
            && latest > self.updates.later
            && self.recorder.status().phase == zveno_core::capture::Phase::Idle
            && !self.recorder.draining()
            && self.ending.is_none()
            && !self.dictating()
    }

    pub(super) fn update_banner(&mut self, ui: &mut egui::Ui) {
        if !self.update_announced() {
            return;
        }
        let fill = theme::palette(ui.ctx()).accent_soft;
        theme::banner(ui, "mise-a-jour", fill, |ui| {
            ui.horizontal_wrapped(|ui| {
                self.update_actions(ui);
                if ui.small_button(tr!("update-later")).clicked() {
                    self.updates.later = self.updates.latest();
                    if let Some(version) = self.updates.later {
                        self.save_preference(LATER_KEY, &version.to_string());
                    }
                }
            });
        });
    }

    fn update_actions(&mut self, ui: &mut egui::Ui) {
        let Some(version) = self.updates.latest() else {
            return;
        };
        ui.label(RichText::new(tr!("update-available", version = version.to_string())).strong());
        if ui.button(tr!("update-see-notes")).clicked() {
            self.updates.notes = true;
        }
        self.copy_command(ui);
    }

    fn copy_command(&mut self, ui: &mut egui::Ui) {
        if !self.updates.packaged {
            return;
        }
        if ui
            .button(tr!("update-copy-command"))
            .on_hover_text(COMMAND)
            .clicked()
        {
            ui.ctx().copy_text(COMMAND.to_owned());
            self.updates.copied = true;
        }
        if self.updates.copied {
            theme::muted(ui, tr!("update-copied"), theme::SECONDARY);
        }
    }

    /// Nouveautés de toutes les versions depuis celle installée.
    pub(super) fn update_window(&mut self, ctx: &egui::Context) {
        let Some(latest) = self.updates.latest().filter(|_| self.updates.notes) else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("nouveautes")).show(ctx, |ui| {
            ui.set_width(520_f32.min(ctx.content_rect().width() - 60.));
            ui.label(RichText::new(tr!("update-notes")).font(theme::title(ui, 24.)));
            ui.add_space(8.);
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 220.).max(120.))
                .show(ui, |ui| {
                    for release in &self.updates.found {
                        ui.label(
                            RichText::new(release.version.to_string())
                                .strong()
                                .size(18.),
                        );
                        for line in preview::lines(&release.notes) {
                            show_line(ui, &line);
                        }
                        ui.add_space(12.);
                    }
                });
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                self.copy_command(ui);
                ui.hyperlink_to(
                    tr!("update-open-page"),
                    format!("https://github.com/EdwinAlkins/zveno/releases/tag/v{latest}"),
                );
                close = ui.button(tr!("close")).clicked();
            });
        });
        if close || modal.should_close() {
            self.updates.notes = false;
        }
    }

    pub(super) fn update_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, tr!("update-title"), tr!("update-help"));
        let mut on = !self.updates.off;
        if theme::checkbox(ui, true, &mut on, tr!("update-notify")).changed() {
            self.updates.off = !on;
            self.save_preference(KEY, if on { "oui" } else { "non" });
        }
        ui.horizontal_wrapped(|ui| {
            theme::muted(
                ui,
                tr!(
                    "update-installed",
                    version = Version::installed().to_string()
                ),
                theme::SECONDARY,
            );
            let checking = self.updates.pending.is_some();
            let ready = self.updates.fetch.is_some() && !checking;
            if ui
                .add_enabled(ready, egui::Button::new(tr!("update-check-now")))
                .clicked()
            {
                self.updates.start(Some(ui.ctx().clone()));
            }
            let state = match self.updates.last {
                _ if checking => tr!("recording-checking"),
                Some(Err(_)) => tr!("update-check-failed"),
                Some(Ok(())) if self.updates.found.is_empty() => {
                    tr!("update-none")
                }
                _ => "",
            };
            if !state.is_empty() {
                theme::muted(ui, state, theme::SECONDARY);
            }
        });
        ui.horizontal_wrapped(|ui| self.update_actions(ui));
    }
}

fn show_line(ui: &mut egui::Ui, line: &Line) {
    let mut row = |text: &str, bullet: bool| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            if bullet {
                ui.label("•  ");
            }
            for (part, bold) in preview::spans(text) {
                let part = RichText::new(part);
                ui.label(if bold { part.strong() } else { part });
            }
        });
    };
    match line {
        Line::Heading { text, .. } => {
            ui.add_space(4.);
            ui.label(RichText::new(text).strong());
        }
        Line::Item(text) => row(text, true),
        Line::Code(text) | Line::Paragraph(text) => row(text, false),
        Line::Blank | Line::Action(_) => ui.add_space(4.),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> Release {
        Release {
            version: Version::parse(version).unwrap(),
            notes: "### New\n\n- **Plus** rapide.".into(),
        }
    }

    fn open(dir: &std::path::Path) -> Zveno {
        let (store, book) = crate::storage::Store::open(dir).unwrap();
        Zveno::new(store, book, || {})
    }

    fn wait(zveno: &mut Zveno) {
        for _ in 0..500 {
            zveno.updates_tick();
            if zveno.updates.last.is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        panic!("vérification sans réponse");
    }

    #[test]
    fn annonce_une_fois_ecartee_jusqu_a_la_version_suivante() {
        let dir = std::env::temp_dir().join(format!("zveno-maj-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut zveno = open(&dir);
        zveno.updates_tick();
        assert!(
            zveno.updates.pending.is_none(),
            "aucune requête sans attache"
        );
        zveno.attach_updates(|| Ok(vec![release("0.0.1"), release("999.0.1")]), true);
        wait(&mut zveno);
        assert!(zveno.update_announced());
        zveno.updates_tick();
        assert!(zveno.updates.pending.is_none(), "une seule par jour");
        zveno.save_preference(LATER_KEY, "999.0.1");
        zveno.shutdown().unwrap();

        let mut zveno = open(&dir);
        zveno.attach_updates(|| Ok(vec![release("999.0.1")]), true);
        wait(&mut zveno);
        assert!(!zveno.update_announced());
        zveno.updates.receive(Ok(vec![release("999.0.2")]));
        assert!(zveno.update_announced());
        // Une panne garde l'annonce déjà lue.
        zveno.updates.receive(Err(UpdateError::Network));
        assert!(zveno.update_announced());
        zveno.updates.off = true;
        assert!(!zveno.update_announced());
        zveno.updates.checked = None;
        zveno.updates_tick();
        assert!(zveno.updates.pending.is_none(), "coupée, aucune requête");
        zveno.shutdown().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
