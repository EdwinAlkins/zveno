//! Essai P04. Données fictives en mémoire, aucun accès audio ou réseau.
//! `--auto` déroule un scénario de frappe fictive, imprime les mesures et ferme la fenêtre.
mod auto;
mod workload;

use carnet_core::Note;
use eframe::egui;
use std::time::{Duration, Instant};
use workload::Timings;

struct Editor {
    note: Note,
    draft: String,
    rows: Vec<String>,
    live: bool,
    visible: bool,
    start: Instant,
    input: Option<Instant>,
    edited: bool,
    times: Timings,
    auto: Option<auto::Script>,
    results: Vec<String>,
    /// Entrée d'une édition dont l'image n'est pas encore présentée.
    pending_cycle: Option<Instant>,
    /// De l'entrée au début de l'image suivante : passe UI, dessin, envoi GPU et échange d'images.
    cycles: Timings,
}

impl Editor {
    fn new() -> Self {
        Self {
            note: Note::default(),
            draft: String::new(),
            rows: workload::transcript(),
            live: false,
            visible: true,
            start: Instant::now(),
            input: None,
            edited: false,
            times: Timings::default(),
            auto: None,
            results: Vec::new(),
            pending_cycle: None,
            cycles: Timings::default(),
        }
    }

    /// Fait avancer le scénario automatique d'une image.
    fn drive(&mut self, ctx: &egui::Context) {
        let Some(script) = &mut self.auto else {
            return;
        };
        ctx.request_repaint_after(auto::INTERVAL / 5);
        if std::env::var_os("P04_TRACE").is_some() {
            let state = match script.state {
                auto::State::Start => "début".to_owned(),
                auto::State::Settling { frames, .. } => format!("stabilisation {frames}"),
                auto::State::Typing { sent, .. } => format!("frappe {sent}"),
                auto::State::Done => "fin".to_owned(),
            };
            eprintln!(
                "trace · phase {} · {state} · {:.0}x{:.0}",
                script.index, script.width, script.height
            );
        }
        match script.state {
            auto::State::Start => match script.phase() {
                Some(phase) => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                        phase.width,
                        720.0,
                    )));
                    self.live = phase.live;
                    self.visible = true;
                    self.draft = auto::long_note(phase.prefill);
                    self.note.replace_text(self.draft.clone());
                    script.state = auto::State::Settling {
                        since: Instant::now(),
                        frames: 0,
                    };
                }
                None => {
                    script.state = auto::State::Done;
                    for line in &self.results {
                        println!("{line}");
                    }
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            },
            auto::State::Settling { since, frames } => {
                let phase = script.phase().expect("phase en cours");
                let sized = (script.width - phase.width).abs() < 2.0;
                if (sized && frames >= auto::SETTLE_FRAMES)
                    || since.elapsed() > auto::SETTLE_TIMEOUT
                {
                    self.times = Timings::default();
                    self.cycles = Timings::default();
                    script.state = auto::State::Typing {
                        sent: 0,
                        last: Instant::now() - auto::INTERVAL,
                    };
                } else {
                    if !sized {
                        // La première demande peut précéder l'ouverture effective de la fenêtre.
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                            phase.width,
                            720.0,
                        )));
                    }
                    script.state = auto::State::Settling {
                        since,
                        frames: frames + 1,
                    };
                }
            }
            auto::State::Typing { sent, .. } if sent >= auto::EDITS_PER_PHASE => {
                let phase = script.phase().expect("phase en cours");
                let ms = |d: Option<Duration>| d.map_or(f64::NAN, |d| d.as_secs_f64() * 1000.0);
                let line = format!(
                    "P04 auto · note {} car · fenêtre {:.0}x{:.0} (visée {:.0}) · niveaux {} · {} éditions · UI p50 {:.2} p95 {:.2} max {:.2} ms · image suivante p50 {:.2} p95 {:.2} max {:.2} ms",
                    phase.prefill,
                    script.width,
                    script.height,
                    phase.width,
                    if phase.live { "oui" } else { "non" },
                    self.times.count(),
                    ms(self.times.percentile(50)),
                    ms(self.times.p95()),
                    ms(self.times.max()),
                    ms(self.cycles.percentile(50)),
                    ms(self.cycles.p95()),
                    ms(self.cycles.max()),
                );
                eprintln!("{line}");
                self.results.push(line);
                script.index += 1;
                script.state = auto::State::Start;
            }
            _ => {}
        }
    }

    fn edit(&mut self, ui: &mut egui::Ui) {
        ui.heading("Mes notes");
        let text = egui::TextEdit::multiline(&mut self.draft)
            .id(egui::Id::unique("note"))
            .hint_text("Markdown · PDF — mémoire")
            .desired_width(f32::INFINITY)
            .desired_rows(12);
        let changed = egui::ScrollArea::vertical()
            .id_salt("notes")
            .show(ui, |ui| ui.add(text).changed())
            .inner;
        if changed {
            self.note.replace_text(self.draft.clone());
            self.edited = true;
        }
    }

    fn transcript(&self, ui: &mut egui::Ui) {
        ui.heading("Verbatim fictif · 90 min");
        let height = ui.text_style_height(&egui::TextStyle::Body);
        egui::ScrollArea::vertical().id_salt("segments").show_rows(
            ui,
            height,
            self.rows.len(),
            |ui, range| {
                for row in &self.rows[range] {
                    ui.add(egui::Label::new(row.as_str()).truncate());
                }
            },
        );
    }
}

impl eframe::App for Editor {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let now = Instant::now();
        if let Some(start) = self.pending_cycle.take() {
            self.cycles.record(now.duration_since(start));
        }
        self.input = Some(now);
        self.edited = false;
        if let Some(script) = &mut self.auto
            && script.inject(raw, now)
        {
            ctx.memory_mut(|m| m.request_focus(egui::Id::unique("note")));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.drive(ui.ctx());
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label("Banc P04 · Données fictives · Notes effacées à la fermeture");
            ui.horizontal_wrapped(|ui| {
                let live = ui.checkbox(&mut self.live, "Niveaux simulés").changed();
                let panel = ui.checkbox(&mut self.visible, "Verbatim").changed();
                let reset = ui.button("Nouvelle mesure").clicked();
                if live || panel || reset {
                    self.times = Timings::default();
                }
            });
            let p95 = self.times.p95().map_or_else(
                || "—".to_owned(),
                |d| format!("{:.2} ms", d.as_secs_f64() * 1000.0),
            );
            ui.label(format!(
                "Entrée → fin de passe UI · p95 {p95} · {} éditions / 2000",
                self.times.count()
            ));
            if self.live {
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
            ui.horizontal_wrapped(|ui| {
                let t = self.start.elapsed().as_secs_f32();
                for (title, freq) in [("Micro", 3.1), ("Sortie", 1.7)] {
                    ui.label(title);
                    let level = if self.live {
                        (freq * t).sin().abs()
                    } else {
                        0.0
                    };
                    ui.add(egui::ProgressBar::new(level).desired_width(90.0));
                }
            });
            ui.separator();
            if self.visible && ui.available_width() >= 700.0 {
                ui.columns(2, |cols| {
                    self.edit(&mut cols[0]);
                    self.transcript(&mut cols[1]);
                });
            } else {
                if self.visible {
                    ui.allocate_ui(egui::vec2(ui.available_width(), 140.0), |ui| {
                        self.transcript(ui)
                    });
                }
                self.edit(ui);
            }
        });
    }

    fn output_hook(&mut self, ctx: &egui::Context, _: &mut egui::FullOutput) {
        if self.edited
            && let Some(start) = self.input.take()
        {
            self.times.record(start.elapsed());
            self.pending_cycle = Some(start);
            ctx.request_repaint();
        }
    }
}

fn main() -> eframe::Result {
    let auto = std::env::args().any(|arg| arg == "--auto");
    eframe::run_native(
        "Zveno · Essai de saisie",
        Default::default(),
        Box::new(move |_| {
            let mut editor = Editor::new();
            editor.auto = auto.then(auto::Script::new);
            Ok(Box::new(editor))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App;

    #[test]
    fn editing_survives_resize_and_only_changes_are_timed() {
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut editor = Editor::new();
        let mut render = |editor: &mut Editor, width, events| {
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 720.0),
                )),
                events,
                ..Default::default()
            };
            editor.raw_input_hook(&ctx, &mut input);
            let mut output = ctx.run_ui(input, |ui| editor.ui(ui, &mut frame));
            editor.output_hook(&ctx, &mut output);
            output.drop_without_applying_deltas();
        };

        render(&mut editor, 1100.0, vec![]);
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique("note")));
        render(
            &mut editor,
            1100.0,
            vec![egui::Event::Text("Mémoire".into())],
        );
        assert_eq!(editor.note.text(), "Mémoire");
        assert_eq!(editor.times.count(), 1);

        editor.live = true;
        render(&mut editor, 480.0, vec![]);
        assert_eq!(editor.times.count(), 1);
        render(
            &mut editor,
            480.0,
            vec![egui::Event::Paste("\n- PDF\n- été".into())],
        );
        assert_eq!(editor.note.text(), "Mémoire\n- PDF\n- été");
        assert_eq!(editor.times.count(), 2);
    }
}
