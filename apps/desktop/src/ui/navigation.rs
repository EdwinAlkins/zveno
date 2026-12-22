use super::{
    Carnet, Entry, clock, friendly_day,
    icons::{self, Icon},
    now_ms, theme,
};
use carnet_core::t;
use eframe::egui::{self, Align2, Color32, FontId, RichText, Stroke, vec2};

fn time(entry: &Entry) -> String {
    let minutes =
        (entry.utc_ms.div_euclid(60_000) + i64::from(entry.offset_minutes)).rem_euclid(1440);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn row(ui: &mut egui::Ui, icon: Icon, label: &str, active: bool, count: Option<usize>) -> bool {
    row_response(ui, icon, label, active, count).clicked()
}

/// Ligne de la barre latérale, avec sa réponse (clic droit compris).
fn row_response(
    ui: &mut egui::Ui,
    icon: Icon,
    label: &str,
    active: bool,
    count: Option<usize>,
) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let space = if count.is_some() { 42. } else { 10. };
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 34.), egui::Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    if active || response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, 8., if active { p.rule } else { p.surface });
    }
    icons::draw(
        ui.painter(),
        icon,
        rect.left_center() + vec2(18., 0.),
        17.,
        if active { p.accent } else { p.muted },
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        label.to_owned(),
        FontId::proportional(14.),
        p.ink,
    );
    job.wrap.max_width = (rect.width() - 36. - space).max(10.);
    job.wrap.max_rows = 1;
    let galley = ui.painter().layout_job(job);
    let pos = rect.left_center() + vec2(35., -galley.size().y * 0.5);
    ui.painter().galley(pos, galley, p.ink);
    if let Some(n) = count {
        ui.painter().text(
            rect.right_center() - vec2(11., 0.),
            Align2::RIGHT_CENTER,
            n,
            FontId::proportional(12.),
            p.muted,
        );
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(label)
}

fn caption(ui: &mut egui::Ui, text: &str) {
    ui.add_space(16.);
    ui.horizontal(|ui| {
        ui.add_space(10.);
        ui.label(
            RichText::new(text)
                .size(12.5)
                .color(theme::palette(ui.ctx()).muted)
                .strong(),
        );
    });
    ui.add_space(3.);
}

impl Carnet {
    pub(super) fn browsing(&self) -> bool {
        self.library || self.open.is_none()
    }

    pub(super) fn browse(&mut self, project: Option<String>) {
        if self.can_switch() {
            if self.compact {
                self.show_home = false;
            }
            self.devices.close();
            self.library = true;
            self.calendar.open = false;
            self.project_filter = project;
            self.focus = false;
            self.capture_prompt = false;
            self.setup = Default::default();
        }
    }

    pub fn settings(&mut self) {
        if self.devices.visible {
            self.devices.close();
        } else if !self.capture_prompt && self.can_switch() {
            if self.compact {
                self.show_home = false;
            }
            self.devices.open();
            self.focus = false;
        }
    }

    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        if self.custom_window {
            // Pastilles sur leur propre rangée, comme la barre latérale de macOS.
            let top = ui.max_rect();
            let row = egui::Rect::from_min_size(
                top.min - egui::vec2(13., 16.),
                egui::vec2(top.width() + 26., 40.),
            );
            super::window::drag_area(ui, row, "barre-laterale");
            ui.horizontal(|ui| {
                ui.add_space(2.);
                super::window::traffic_lights(ui);
            });
            ui.add_space(6.);
        }
        ui.horizontal(|ui| {
            ui.add_space(6.);
            icons::inline(ui, Icon::Book, 25., p.ink);
            ui.label(RichText::new("Zveno").font(theme::title(ui, 21.)));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::toggle_sidebar(ui) {
                    self.show_home = false;
                }
            });
        });
        ui.add_space(14.);
        if self.search.fields(ui) {
            self.flush();
        }
        ui.add_space(7.);
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            if row(
                ui,
                Icon::Settings,
                t!("Réglages", "Settings"),
                self.devices.visible,
                None,
            ) {
                self.settings();
            }
            ui.separator();
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                if self.search.active() {
                    self.search_results(ui);
                    return;
                }
                ui.spacing_mut().item_spacing.y = 2.;
                let calendar = self.calendar_active();
                let home = self.browsing() && !self.devices.visible && !calendar;
                if row(
                    ui,
                    Icon::Home,
                    t!("Accueil", "Home"),
                    home && self.project_filter.is_none(),
                    None,
                ) {
                    self.browse(None);
                }
                if self.agenda.is_some()
                    && row(ui, Icon::Calendar, t!("Agenda", "Calendar"), calendar, None)
                {
                    self.show_calendar();
                }
                egui::ScrollArea::vertical()
                    .id_salt("navigation")
                    .show(ui, |ui| {
                        self.upcoming_meetings(ui);
                        let mut projects = std::collections::BTreeMap::new();
                        for entry in &self.entries {
                            if !entry.project.is_empty() {
                                *projects.entry(entry.project.as_str()).or_insert(0) += 1;
                            }
                        }
                        if !projects.is_empty() {
                            caption(ui, t!("Projets", "Projects"));
                        }
                        let mut choice = None;
                        for (project, count) in projects {
                            if row(
                                ui,
                                Icon::Folder,
                                project,
                                home && self.project_filter.as_deref() == Some(project),
                                Some(count),
                            ) {
                                choice = Some(project.to_owned());
                            }
                        }
                        if let Some(project) = choice {
                            self.browse(Some(project));
                        }
                        if !self.entries.is_empty() {
                            caption(ui, t!("Notes récentes", "Recent notes"));
                        }
                        let mut chosen = None;
                        let recent: Vec<Entry> = self.entries.iter().take(12).cloned().collect();
                        for entry in &recent {
                            let current = !home
                                && !self.devices.visible
                                && self.open_note() == Some(&entry.id);
                            let response =
                                row_response(ui, Icon::Note, &entry.title, current, None);
                            if response.clicked() {
                                chosen = Some(entry.id.clone());
                            }
                            self.note_context_menu(&response, &entry.id);
                        }
                        if let Some(id) = chosen {
                            self.open(&id);
                        }
                    });
            });
        });
    }

    fn search_results(&mut self, ui: &mut egui::Ui) {
        let question = self.search.input().to_owned();
        self.corpus_button(ui, &question);
        if let Some(id) = self.search.results(ui, self.open.as_ref().map(|o| &o.id)) {
            self.open(&id);
        }
        if let Some((session, segment)) = self.search.jump.take() {
            self.open_passage(&session, &segment);
        }
    }

    /// Ouvre la note d'une séance et montre un passage dans le verbatim.
    pub(super) fn open_passage(&mut self, session: &str, segment: &str) {
        if let Some(id) = self
            .entries
            .iter()
            .find(|e| e.session.as_str() == session)
            .map(|e| e.id.clone())
        {
            self.open(&id);
            if self.open_note() == Some(&id) {
                self.show_transcript(carnet_core::SegmentId::new(segment).ok());
            }
        }
    }

    pub(super) fn library_page(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let title = self
            .project_filter
            .as_deref()
            .unwrap_or(t!("Mes notes", "My notes"));
        ui.label(RichText::new(title).font(theme::title(ui, 32.)));
        ui.add_space(12.);
        if self.entries.is_empty() {
            egui::Frame::new().fill(p.surface).stroke(Stroke::new(1.,p.rule)).corner_radius(18.).inner_margin(26.).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(12.);
                    icons::inline(ui,Icon::Book,46.,p.ink);
                    ui.add_space(10.);
                    ui.label(RichText::new(t!("Votre première note", "Your first note")).font(theme::title(ui,23.)));
                    ui.label(RichText::new(t!("Écrivez librement. Vos notes sont sauvegardées sur cet ordinateur.", "Write freely. Your notes are saved on this computer.")).size(super::theme::UI).color(p.muted));
                    ui.add_space(12.);
                    if ui.add(egui::Button::new(RichText::new(t!("+  Créer une note", "+  Create a note")).color(p.paper)).fill(p.accent).corner_radius(20.).min_size(vec2(150.,38.))).clicked() {
                        self.new_note();
                    }
                    ui.add_space(10.);
                });
            });
            ui.add_space(10.);
            if row(
                ui,
                Icon::Wave,
                t!(
                    "Tester un micro ou un haut-parleur",
                    "Test a microphone or speaker"
                ),
                false,
                None,
            ) {
                self.settings();
            }
            return;
        }
        let now = now_ms();
        let offset = clock::local_offset_minutes(now);
        let today = clock::local_day(now, offset);
        let yesterday = clock::local_day(now - 86_400_000, offset);
        let mut chosen = None;
        // Réponses des notes affichées, pour leur menu du clic droit après la boucle.
        let mut menus: Vec<(egui::Response, carnet_core::NoteId)> = Vec::new();
        let mut entries = self
            .entries
            .iter()
            .filter(|entry| {
                self.project_filter
                    .as_ref()
                    .is_none_or(|project| &entry.project == project)
            })
            .peekable();
        let Some(_) = entries.peek() else {
            ui.label(t!(
                "Aucune note dans ce projet.",
                "No notes in this project."
            ));
            return;
        };
        let mut day = String::new();
        if ui.available_width() > 435. {
            let recent = entries.by_ref().take(4).collect::<Vec<_>>();
            egui::Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1., p.rule))
                .corner_radius(17.)
                .inner_margin(egui::Margin::symmetric(13, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for entry in recent {
                        let key = entry.day();
                        if key != day && !day.is_empty() {
                            ui.separator();
                        }
                        let date = (key != day).then(|| friendly_day(&key, &today, &yesterday));
                        let response = recent_row(ui, entry, date.as_deref());
                        if response.clicked() {
                            chosen = Some(entry.id.clone());
                        }
                        menus.push((response, entry.id.clone()));
                        day = key;
                    }
                });
            ui.add_space(18.);
        }
        let mut group = String::new();
        for entry in entries {
            let key = entry.day();
            if key != group {
                if !group.is_empty() {
                    ui.add_space(14.);
                }
                ui.label(
                    RichText::new(friendly_day(&key, &today, &yesterday))
                        .small()
                        .strong()
                        .color(p.muted),
                );
                ui.add_space(1.);
                group = key;
            }
            let response = note_card(ui, entry);
            if response.clicked() {
                chosen = Some(entry.id.clone());
            }
            menus.push((response, entry.id.clone()));
        }
        for (response, note) in menus {
            self.note_context_menu(&response, &note);
        }
        if let Some(id) = chosen {
            self.open(&id);
        }
    }
}

fn recent_row(ui: &mut egui::Ui, entry: &Entry, date: Option<&str>) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 54.), egui::Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(r, 9., p.paper);
    }
    let y = r.center().y;
    if let Some(date) = date {
        let numeric = entry.day();
        let number = numeric
            .split('-')
            .next_back()
            .unwrap_or("")
            .trim_start_matches('0');
        let month = friendly_day(&numeric, "", "")
            .split_whitespace()
            .nth(1)
            .unwrap_or("")
            .to_owned();
        let label = if date.starts_with(number) {
            numeric.split('-').next().unwrap_or("")
        } else {
            date
        };
        ui.painter().text(
            egui::pos2(r.left() + 25., y - 2.),
            Align2::CENTER_CENTER,
            number,
            theme::title(ui, 26.),
            p.ink,
        );
        ui.painter().text(
            egui::pos2(r.left() + 49., y - 9.),
            Align2::LEFT_CENTER,
            month,
            FontId::proportional(13.),
            p.ink,
        );
        ui.painter().text(
            egui::pos2(r.left() + 49., y + 9.),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(12.),
            p.muted,
        );
    }
    let x = r.left() + 145.;
    ui.painter().rect_filled(
        egui::Rect::from_min_size(egui::pos2(x, y - 17.), vec2(3., 34.)),
        2.,
        project_color(entry, false),
    );
    note_text(ui, entry, r, x + 15., 30.);
    icons::draw(
        ui.painter(),
        Icon::Arrow,
        r.right_center() - vec2(15., 0.),
        16.,
        p.muted,
    );
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&entry.title)
}

fn note_card(ui: &mut egui::Ui, entry: &Entry) -> egui::Response {
    let p = theme::palette(ui.ctx());
    let (r, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), 54.), egui::Sense::click());
    if !ui.is_rect_visible(r) {
        return response;
    }
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(r, 10., p.surface);
    }
    let center = r.left_center() + vec2(24., 0.);
    ui.painter().rect_filled(
        egui::Rect::from_center_size(center, vec2(34., 34.)),
        9.,
        project_color(entry, ui.ctx().theme() == egui::Theme::Dark),
    );
    icons::draw(ui.painter(), Icon::Note, center, 18., p.ink);
    note_text(ui, entry, r, r.left() + 54., 0.);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&entry.title)
}

fn project_color(entry: &Entry, dark: bool) -> Color32 {
    let palette = if dark {
        [0x424F35, 0x514539, 0x40435A, 0x543843, 0x324D49]
    } else {
        [0xE2EABD, 0xF9E4B7, 0xDDE4FA, 0xF4DAE4, 0xD2EBE3]
    }
    .map(|v| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8));
    let key = if entry.project.is_empty() {
        &entry.title
    } else {
        &entry.project
    };
    let idx = key
        .bytes()
        .fold(0usize, |s, v| s.wrapping_mul(31).wrapping_add(v as usize))
        % palette.len();
    palette[idx]
}

fn note_text(ui: &egui::Ui, entry: &Entry, r: egui::Rect, x: f32, pad: f32) {
    let p = theme::palette(ui.ctx());
    let y = r.center().y;
    let right = r.right() - pad - 8.;
    let project = if entry.project.is_empty() {
        t!("Sans projet", "No project")
    } else {
        &entry.project
    };
    for (text, size, dy, color) in [
        (&entry.title[..], 15.5, -10., p.ink),
        (project, 13., 11., p.muted),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            FontId::proportional(size),
            color,
        );
        job.wrap.max_width = (right - 50. - x).max(10.);
        job.wrap.max_rows = 1;
        let galley = ui.painter().layout_job(job);
        ui.painter()
            .galley(egui::pos2(x, y + dy - galley.size().y * 0.5), galley, color);
    }
    ui.painter().text(
        egui::pos2(right, y),
        Align2::RIGHT_CENTER,
        time(entry),
        FontId::proportional(13.),
        p.muted,
    );
}
