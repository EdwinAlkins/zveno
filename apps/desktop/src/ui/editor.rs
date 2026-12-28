//! Éditeur central de la note (titre, pastilles, texte) et aperçu local du rendu.
use super::*;
use carnet_core::t;

impl Carnet {
    pub(super) fn editor(&mut self, ui: &mut egui::Ui, now: Instant) {
        let p = theme::palette(ui.ctx());
        // Colonne de lecture centrée, environ 70 caractères.
        let area = ui.available_rect_before_wrap();
        if self.calendar_active() {
            // B06 · Le calendrier prend toute la largeur.
            let page = area.shrink2(egui::vec2(28.0, 0.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(page), |ui| {
                ui.add_space(if page.height() > 560. { 25. } else { 6. });
                self.calendar_page(ui);
            });
            return;
        }
        let width = theme::column_width(area.width());
        let column = egui::Rect::from_min_size(
            egui::pos2(area.center().x - width / 2.0, area.top()),
            egui::vec2(width, area.height()),
        )
        .shrink2(egui::vec2(24.0, 0.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
            if self.devices.visible || self.browsing() {
                let audio = self.devices.visible;
                egui::ScrollArea::vertical()
                    .id_salt(("pages", audio, &self.project_filter))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - 10.).max(80.));
                        ui.add_space(if ui.available_height() > 560. {
                            25.
                        } else {
                            6.
                        });
                        if audio {
                            let status = self.recorder.status();
                            let idle = status.phase == carnet_core::capture::Phase::Idle
                                && !status.closing
                                && !self.capture_prompt;
                            self.settings_page(ui, idle);
                        } else {
                            self.library_page(ui);
                        }
                        ui.add_space(28.);
                    });
                return;
            }
            let Some(open) = &self.open else { return };
            let (mut title, mut project) = (open.title.clone(), open.project.clone());
            let note = open.id.clone();
            ui.add_space(if area.height() > 520. { 34. } else { 8. });
            ui.add(
                egui::TextEdit::singleline(&mut title)
                    .font(theme::title(ui, if width > 520. { 33. } else { 25. }))
                    .hint_text(t!("Sans titre", "Untitled"))
                    .frame(egui::Frame::NONE)
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(3.);
            let chip = egui::Frame::new()
                .stroke(egui::Stroke::new(1., p.rule))
                .corner_radius(15.)
                .inner_margin(egui::Margin::symmetric(10, 4));
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().interact_size.y = 20.;
                if let Some(entry) = self.entries.iter().find(|e| e.id == note) {
                    let now = now_ms();
                    let offset = clock::local_offset_minutes(now);
                    let day = friendly_day(
                        &entry.day(),
                        &clock::local_day(now, offset),
                        &clock::local_day(now - 86_400_000, offset),
                    );
                    chip.show(ui, |ui| {
                        ui.horizontal(|ui| {
                            icons::inline(ui, icons::Icon::Calendar, 15., p.muted);
                            super::theme::muted(ui, day, super::theme::SECONDARY);
                        })
                    });
                }
                chip.show(ui, |ui| {
                    ui.horizontal(|ui| {
                        icons::inline(ui, icons::Icon::Folder, 15., p.muted);
                        ui.add(
                            egui::TextEdit::singleline(&mut project)
                                .font(egui::FontId::proportional(13.))
                                .align(egui::Align2::LEFT_CENTER)
                                .text_color(p.muted)
                                .hint_text(
                                    egui::RichText::new(t!("Ajouter un projet", "Add a project"))
                                        .size(super::theme::SECONDARY)
                                        .color(p.muted),
                                )
                                .frame(egui::Frame::NONE)
                                .desired_width(112.),
                        );
                    })
                });
                self.meeting_chip(ui, &note);
                self.actions_chip(ui);
            });
            ui.add_space(22.);
            self.set_title(title, now);
            self.set_project(project, now);
            if self.show_preview {
                if self.reading_view.is_none() {
                    let kept = egui::TextEdit::load_state(ui.ctx(), editor_id())
                        .and_then(|s| s.cursor.char_range());
                    self.reading_view = Some(kept);
                }
                if let Some(event) = self.preview(ui) {
                    self.action_event(event, now);
                }
                return;
            }
            // Retour de l'aperçu : l'éditeur reprend le focus et la sélection d'avant.
            let restore = self.reading_view.take();
            if restore.is_some() {
                self.focus = true;
            }
            let Some(open) = &self.open else { return };
            let mut text = open.draft.text().to_owned();
            let bold = ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::B));
            // Remplir la hauteur visible sans la dépasser : la barre de défilement
            // n'apparaît que lorsque le texte déborde.
            let output = egui::ScrollArea::vertical()
                .id_salt("editeur")
                .auto_shrink(false)
                .show(ui, |ui| {
                    ui.set_max_width(ui.available_width() - theme::SCROLL_GUTTER);
                    let fill = ui.available_size();
                    egui::TextEdit::multiline(&mut text)
                        .id(editor_id())
                        .hint_text(t!(
                            "Écrivez librement. Zveno enregistre tout seul.",
                            "Write freely. Zveno saves by itself."
                        ))
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY)
                        .desired_rows(1)
                        .min_size(fill)
                        .show(ui)
                })
                .inner;
            if self.focus {
                output.response.request_focus();
                self.focus = false;
            }
            if let Some(Some(range)) = restore {
                let mut state = output.state.clone();
                state.cursor.set_char_range(Some(range));
                state.store(ui.ctx(), editor_id());
            }
            if bold && let Some(range) = output.cursor_range {
                let (a, b) = (range.primary.index.0, range.secondary.index.0);
                let (marked, start, end) = markup::toggle_bold(&text, a, b);
                text = marked;
                let mut state = output.state;
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(start),
                        egui::text::CCursor::new(end),
                    )));
                state.store(ui.ctx(), editor_id());
            }
            self.edit(text, now);
        });
    }

    /// Mode lecture : la note mise en forme à la place de l'éditeur, comme une page.
    pub(super) fn preview(&mut self, ui: &mut egui::Ui) -> Option<actions::Event> {
        let actions = self.note_actions();
        let p = theme::palette(ui.ctx());
        let text = self.text()?;
        let mut event = None;
        if text.trim().is_empty() {
            ui.label(
                egui::RichText::new(t!(
                    "L'aperçu s'affiche dès que la note contient du texte.",
                    "The preview appears as soon as the note contains text."
                ))
                .color(p.muted),
            );
            return None;
        }
        let body = egui::FontId::proportional(theme::BODY);
        let strong = egui::FontId::new(theme::BODY, theme::strong_family());
        let rich = |line: &str, color: egui::Color32| {
            let mut job = egui::text::LayoutJob::default();
            for (part, bold) in preview::spans(line) {
                let font = if bold { strong.clone() } else { body.clone() };
                job.append(&part, 0.0, egui::TextFormat::simple(font, color));
            }
            // La largeur vient de l'étiquette, qui passe à la ligne (voir plus bas).
            job
        };
        egui::ScrollArea::vertical()
            .id_salt("apercu")
            .auto_shrink(false)
            .show(ui, |ui| {
                // Borner à la colonne : sans cela, une puce (rangée horizontale) ne passe jamais
                // à la ligne dans egui, déborde à droite et élargit le contenu au défilement.
                ui.set_max_width(ui.available_width() - theme::SCROLL_GUTTER);
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                ui.spacing_mut().item_spacing.y = 5.0;
                let mut first = true;
                for line in preview::with_actions(text, &actions) {
                    match line {
                        preview::Line::Action(action) => {
                            event = actions::row(ui, &action, rich(&action.text, p.ink))
                                .or(event.take());
                        }
                        preview::Line::Heading { level, text } => {
                            let size = match level {
                                1 => 26.0,
                                2 => 22.0,
                                3 => 18.5,
                                _ => 16.5,
                            };
                            if !first {
                                ui.add_space(if level <= 2 { 18.0 } else { 12.0 });
                            }
                            let font = if level <= 2 {
                                theme::title(ui, size)
                            } else {
                                egui::FontId::new(size, theme::strong_family())
                            };
                            let text = preview::spans(&text)
                                .into_iter()
                                .map(|(t, _)| t)
                                .collect::<String>();
                            ui.label(egui::RichText::new(text).font(font).color(p.ink));
                            if level <= 2 {
                                let y = ui.cursor().top() + 1.0;
                                ui.painter().hline(
                                    ui.max_rect().x_range(),
                                    y,
                                    egui::Stroke::new(1.0, p.rule),
                                );
                                ui.add_space(6.0);
                            }
                            ui.add_space(2.0);
                        }
                        preview::Line::Item(text) => {
                            ui.horizontal_top(|ui| {
                                ui.add_space(6.0);
                                super::theme::muted(ui, "•", super::theme::BODY);
                                ui.add_space(2.0);
                                ui.label(rich(&text, p.ink));
                            });
                        }
                        preview::Line::Code(text) => {
                            ui.label(egui::RichText::new(text).monospace().color(p.ink));
                        }
                        preview::Line::Paragraph(text) => match preview::emphasis(&text) {
                            Some(soft) => {
                                ui.label(
                                    egui::RichText::new(soft)
                                        .italics()
                                        .size(theme::SECONDARY)
                                        .color(p.muted),
                                );
                            }
                            None => {
                                ui.label(rich(&text, p.ink));
                            }
                        },
                        preview::Line::Blank => ui.add_space(4.0),
                    }
                    first = false;
                }
                ui.add_space(24.0);
            });
        event
    }
}
