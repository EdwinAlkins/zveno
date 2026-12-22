//! B06 · Vue calendrier de l'agenda : semaine en colonnes, fiche de la réunion choisie
//! (visio, documents joints comme les notes de Gemini, participants, description).
use super::icons::Icon;
use super::{Carnet, clock, theme};
use crate::agenda::Meeting;
use carnet_core::{t, tf};
use eframe::egui::{self, Align2, FontId, Rect, RichText, Sense, Stroke, pos2, vec2};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, Zoned};

/// Hauteur d'une heure dans la grille.
const HOUR: f32 = 46.;
/// Colonne des heures.
const GUTTER: f32 = 50.;
/// Largeur de la fiche à côté de la grille.
const CARD: f32 = 330.;

/// État de la vue calendrier.
#[derive(Default)]
pub(super) struct CalendarState {
    pub open: bool,
    /// Semaine affichée, relative à la semaine en cours.
    week: i64,
    /// Réunion choisie : (UID, début).
    selected: Option<(String, i64)>,
    /// La grille a déjà été placée sur l'heure courante pour cette semaine.
    scrolled: bool,
}

enum Action {
    Week(i64),
    Select(Option<(String, i64)>),
    Prepare(Meeting),
    Link(String),
    Open(carnet_core::NoteId),
    Connect,
}

fn zoned(ms: i64, tz: &TimeZone) -> Zoned {
    Timestamp::from_millisecond(ms)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_zoned(tz.clone())
}

fn add_days(date: Date, days: i64) -> Date {
    date.checked_add(Span::new().days(days)).unwrap_or(date)
}

fn day_ms(date: Date, tz: &TimeZone) -> i64 {
    date.to_zoned(tz.clone())
        .map_or(0, |z| z.timestamp().as_millisecond())
}

fn weekday(date: Date) -> usize {
    date.weekday().to_monday_zero_offset() as usize
}

fn month(date: Date) -> &'static str {
    clock::month(date.month() as usize)
}

/// « 21 – 27 décembre 2026 », « 29 décembre 2026 – 4 janvier 2027 ».
fn week_label(start: Date) -> String {
    let end = add_days(start, 6);
    if start.year() != end.year() {
        format!(
            "{} {} {} – {} {} {}",
            start.day(),
            month(start),
            start.year(),
            end.day(),
            month(end),
            end.year()
        )
    } else if start.month() != end.month() {
        format!(
            "{} {} – {} {} {}",
            start.day(),
            month(start),
            end.day(),
            month(end),
            end.year()
        )
    } else {
        format!(
            "{} – {} {} {}",
            start.day(),
            end.day(),
            month(end),
            end.year()
        )
    }
}

fn hhmm(z: &Zoned) -> String {
    format!("{:02}:{:02}", z.hour(), z.minute())
}

/// « lundi 21 décembre · 09:30 – 10:00 ».
fn when_long(m: &Meeting, tz: &TimeZone) -> String {
    let (a, b) = (zoned(m.start_utc_ms, tz), zoned(m.end_utc_ms, tz));
    let date = a.date();
    format!(
        "{} {} {} · {} – {}",
        clock::day(weekday(date)),
        date.day(),
        month(date),
        hhmm(&a),
        hhmm(&b)
    )
}

/// Colonnes côte à côte pour les réunions qui se chevauchent : (index, colonne, colonnes).
fn lanes(meetings: &[&Meeting]) -> Vec<(usize, usize, usize)> {
    let mut order: Vec<usize> = (0..meetings.len()).collect();
    order.sort_by_key(|&i| (meetings[i].start_utc_ms, -meetings[i].end_utc_ms));
    let mut out = Vec::new();
    let mut group: Vec<(usize, usize)> = Vec::new();
    let mut ends: Vec<i64> = Vec::new();
    let mut group_end = i64::MIN;
    let flush = |group: &mut Vec<(usize, usize)>, ends: &mut Vec<i64>, out: &mut Vec<_>| {
        let n = ends.len().max(1);
        out.extend(group.drain(..).map(|(i, lane)| (i, lane, n)));
        ends.clear();
    };
    for i in order {
        let m = meetings[i];
        let end = m.end_utc_ms.max(m.start_utc_ms + 15 * 60_000);
        if m.start_utc_ms >= group_end {
            flush(&mut group, &mut ends, &mut out);
        }
        let lane = match ends.iter().position(|&e| e <= m.start_utc_ms) {
            Some(lane) => {
                ends[lane] = end;
                lane
            }
            None => {
                ends.push(end);
                ends.len() - 1
            }
        };
        group.push((i, lane));
        group_end = group_end.max(end);
    }
    flush(&mut group, &mut ends, &mut out);
    out
}

impl Carnet {
    pub(super) fn calendar_active(&self) -> bool {
        self.calendar.open && self.browsing() && !self.devices.visible
    }

    /// Ouvre l'agenda sur la semaine et la fiche de cette réunion.
    pub(super) fn show_meeting(&mut self, meeting: &Meeting) {
        self.show_calendar();
        let tz = TimeZone::system();
        let today = zoned(super::now_ms(), &tz).date();
        let day = zoned(meeting.start_utc_ms, &tz).date();
        let monday = |d: Date| add_days(d, -i64::from(d.weekday().to_monday_zero_offset()));
        self.calendar.week = (monday(day) - monday(today)).get_days() as i64 / 7;
        self.calendar.scrolled = false;
        self.calendar.selected = Some((meeting.uid.clone(), meeting.start_utc_ms));
    }

    pub fn show_calendar(&mut self) {
        self.browse(None);
        if self.browsing() {
            self.calendar.open = true;
            self.calendar.week = 0;
            self.calendar.scrolled = false;
        }
    }

    /// Page calendrier, sur toute la largeur de la zone centrale.
    pub(super) fn calendar_page(&mut self, ui: &mut egui::Ui) {
        let p = theme::palette(ui.ctx());
        let tz = TimeZone::system();
        let now = super::now_ms();
        let today = zoned(now, &tz).date();
        let this_week = add_days(today, -(weekday(today) as i64));
        let start = add_days(this_week, 7 * self.calendar.week);
        let days: Vec<Date> = (0..7).map(|i| add_days(start, i)).collect();
        let (from, to) = (day_ms(start, &tz), day_ms(add_days(start, 7), &tz));
        let view = self.agenda.as_ref().map(|a| a.view()).unwrap_or_default();
        let mut action = None;

        ui.horizontal(|ui| {
            ui.label(RichText::new(t!("Agenda", "Calendar")).font(theme::title(ui, 32.)));
            ui.add_space(14.);
            ui.label(
                RichText::new(week_label(start))
                    .size(theme::UI)
                    .color(p.muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.;
                if ui
                    .button("›")
                    .on_hover_text(t!("Semaine suivante", "Next week"))
                    .clicked()
                {
                    action = Some(Action::Week(self.calendar.week + 1));
                }
                if ui
                    .add_enabled(
                        self.calendar.week != 0,
                        egui::Button::new(t!("Aujourd’hui", "Today")),
                    )
                    .clicked()
                {
                    action = Some(Action::Week(0));
                }
                if ui
                    .button("‹")
                    .on_hover_text(t!("Semaine précédente", "Previous week"))
                    .clicked()
                {
                    action = Some(Action::Week(self.calendar.week - 1));
                }
            });
        });
        ui.add_space(10.);

        if !view.linked {
            egui::Frame::new()
                .fill(p.surface)
                .stroke(Stroke::new(1., p.rule))
                .corner_radius(18.)
                .inner_margin(26.)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().min(560.));
                    super::icons::inline(ui, Icon::Calendar, 40., p.ink);
                    ui.add_space(8.);
                    ui.label(RichText::new(t!("Aucun agenda branché", "No calendar connected")).font(theme::title(ui, 22.)));
                    ui.label(
                        RichText::new(
                            t!("Importez l’export de Google Agenda, ou collez son adresse secrète iCal, pour voir vos réunions ici.", "Import a Google Calendar export, or paste its secret iCal address, to see your meetings here."),
                        )
                        .size(theme::UI)
                        .color(p.muted),
                    );
                    ui.add_space(10.);
                    if ui.add(theme::primary(ui, t!("Brancher l’agenda", "Connect calendar"))).clicked() {
                        action = Some(Action::Connect);
                    }
                });
            self.calendar_apply(action);
            return;
        }

        // Agenda branché mais illisible : le dire plutôt que montrer une semaine vide.
        if let Some(error) = view.error {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(p.signal, super::agenda::error_text(error));
                if ui
                    .small_button(t!("Réglages de l’agenda", "Calendar settings"))
                    .clicked()
                {
                    action = Some(Action::Connect);
                }
            });
            ui.add_space(6.);
        }

        let week: Vec<Meeting> = view
            .meetings
            .iter()
            .filter(|m| m.end_utc_ms.max(m.start_utc_ms) > from && m.start_utc_ms < to)
            .cloned()
            .collect();
        let selected = self.calendar.selected.as_ref().and_then(|(uid, at)| {
            view.meetings
                .iter()
                .find(|m| &m.uid == uid && m.start_utc_ms == *at)
                .cloned()
        });
        let linked = selected.as_ref().and_then(|m| self.note_for_meeting(m));
        let outside =
            from < now - crate::agenda::HISTORY_MS || to > now + crate::agenda::CALENDAR_SPAN_MS;
        if let Some(t) = view.imported_utc_ms {
            let days_old = (now - t) / 86_400_000;
            if days_old >= 7 || to > t + crate::agenda::CALENDAR_SPAN_MS {
                ui.label(
                    RichText::new(tf!(
                        "Export importé il y a {days_old} j : les réunions ajoutées depuis n’apparaissent pas.", "Export imported {days_old} d ago: meetings added since then are not shown."
                    ))
                    .size(theme::SMALL)
                    .color(p.muted),
                );
            }
        }
        if outside {
            ui.label(
                RichText::new(t!(
                    "L’agenda affiche deux ans en arrière et six semaines à venir.",
                    "The calendar shows two years back and six weeks ahead."
                ))
                .size(theme::SMALL)
                .color(p.muted),
            );
        }

        let width = ui.available_width();
        let wide = width >= 640. + CARD;
        if let Some(meeting) = selected.as_ref().filter(|_| !wide) {
            // Fiche seule, avec retour à la semaine.
            if ui.button(t!("‹  Semaine", "‹  Week")).clicked() {
                action = Some(Action::Select(None));
            }
            ui.add_space(6.);
            egui::ScrollArea::vertical()
                .id_salt("fiche-reunion")
                .show(ui, |ui| {
                    if let Some(a) = meeting_card(ui, meeting, &tz, now, linked.as_ref()) {
                        action = Some(a);
                    }
                });
        } else if width < 560. {
            egui::ScrollArea::vertical()
                .id_salt("liste-semaine")
                .show(ui, |ui| {
                    if let Some(a) = week_list(ui, &days, &week, &tz, now) {
                        action = Some(a);
                    }
                });
        } else {
            let grid_width = if wide && selected.is_some() {
                width - CARD - 16.
            } else {
                width
            };
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(grid_width);
                    let scroll = (!self.calendar.scrolled).then(|| {
                        let first = week
                            .iter()
                            .map(|m| zoned(m.start_utc_ms, &tz).hour())
                            .min()
                            .unwrap_or(8)
                            .min(8);
                        let target = if self.calendar.week == 0 {
                            zoned(now, &tz).hour().saturating_sub(1).max(first)
                        } else {
                            first
                        };
                        (target - first.min(target)) as f32 * HOUR
                    });
                    self.calendar.scrolled = true;
                    if let Some(a) =
                        week_grid(ui, &days, &week, &tz, now, selected.as_ref(), scroll)
                    {
                        action = Some(a);
                    }
                });
                if let Some(meeting) = selected.as_ref().filter(|_| wide) {
                    ui.add_space(16.);
                    ui.vertical(|ui| {
                        ui.set_width(CARD);
                        egui::ScrollArea::vertical()
                            .id_salt("fiche-reunion")
                            .show(ui, |ui| {
                                if let Some(a) =
                                    meeting_card(ui, meeting, &tz, now, linked.as_ref())
                                {
                                    action = Some(a);
                                }
                            });
                    });
                }
            });
        }
        self.calendar_apply(action);
    }

    fn calendar_apply(&mut self, action: Option<Action>) {
        match action {
            Some(Action::Week(week)) => {
                self.calendar.week = week;
                self.calendar.scrolled = false;
            }
            Some(Action::Select(choice)) => self.calendar.selected = choice,
            Some(Action::Prepare(meeting)) => self.prepare_meeting(&meeting),
            Some(Action::Link(url)) => crate::notify::open_link(&url),
            Some(Action::Open(note)) => self.open(&note),
            Some(Action::Connect) => {
                self.open_settings(super::settings::SettingsTab::Agenda);
            }
            None => {}
        }
    }
}

/// Grille de la semaine : jours en colonnes, heures en lignes.
fn week_grid(
    ui: &mut egui::Ui,
    days: &[Date],
    week: &[Meeting],
    tz: &TimeZone,
    now: i64,
    selected: Option<&Meeting>,
    scroll: Option<f32>,
) -> Option<Action> {
    let p = theme::palette(ui.ctx());
    let mut action = None;
    let today = zoned(now, tz).date();
    let width = ui.available_width();
    let column = (width - GUTTER) / 7.;

    // En-tête des jours.
    let (head, _) = ui.allocate_exact_size(vec2(width, 46.), Sense::hover());
    let painter = ui.painter_at(head);
    for (i, day) in days.iter().enumerate() {
        let x = head.left() + GUTTER + column * i as f32;
        let center = x + column / 2.;
        painter.text(
            pos2(center, head.top() + 9.),
            Align2::CENTER_CENTER,
            clock::short_day(i),
            FontId::proportional(theme::SMALL),
            p.muted,
        );
        let number = pos2(center, head.top() + 30.);
        let ink = if *day == today {
            painter.circle_filled(number, 13., p.signal);
            egui::Color32::WHITE
        } else {
            p.ink
        };
        painter.text(
            number,
            Align2::CENTER_CENTER,
            day.day().to_string(),
            FontId::proportional(16.),
            ink,
        );
    }

    let local: Vec<(Zoned, Zoned)> = week
        .iter()
        .map(|m| (zoned(m.start_utc_ms, tz), zoned(m.end_utc_ms, tz)))
        .collect();
    let first = local
        .iter()
        .map(|(a, _)| a.hour())
        .min()
        .unwrap_or(8)
        .min(8);
    let last = local
        .iter()
        .map(|(a, b)| {
            if b.date() > a.date() {
                24
            } else {
                b.hour() + i8::from(b.minute() > 0)
            }
        })
        .max()
        .unwrap_or(19)
        .clamp(19, 24);
    let hours = (last - first).max(1) as f32;

    let mut area = egui::ScrollArea::vertical()
        .id_salt("semaine")
        .auto_shrink([false, false]);
    if let Some(offset) = scroll {
        // Pas plus loin que ce qui dépasse : sinon egui ramène la grille à l'image suivante.
        let overflow = (hours * HOUR + 10. - ui.available_height()).max(0.);
        area = area.vertical_scroll_offset(offset.min(overflow));
    }
    area.show(ui, |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(width, hours * HOUR + 10.), Sense::hover());
        let top = rect.top() + 6.;
        let painter = ui.painter_at(rect);
        let y_of = |z: &Zoned| top + ((z.hour() - first) as f32 + z.minute() as f32 / 60.) * HOUR;
        // Jour courant légèrement teinté, colonnes et heures.
        for (i, day) in days.iter().enumerate() {
            let x = rect.left() + GUTTER + column * i as f32;
            if *day == today {
                painter.rect_filled(
                    Rect::from_min_max(pos2(x, top), pos2(x + column, top + hours * HOUR)),
                    0.,
                    p.accent_soft.gamma_multiply(0.25),
                );
            }
            painter.line_segment(
                [pos2(x, top), pos2(x, top + hours * HOUR)],
                Stroke::new(1., p.rule),
            );
        }
        for h in 0..=(last - first) {
            let y = top + h as f32 * HOUR;
            painter.line_segment(
                [pos2(rect.left() + GUTTER - 4., y), pos2(rect.right(), y)],
                Stroke::new(1., p.rule),
            );
            if h < last - first {
                painter.text(
                    pos2(rect.left() + GUTTER - 9., y),
                    Align2::RIGHT_CENTER,
                    format!("{:02}:00", first + h),
                    FontId::proportional(11.5),
                    p.muted,
                );
            }
        }

        for (i, day) in days.iter().enumerate() {
            let x = rect.left() + GUTTER + column * i as f32;
            let of_day: Vec<usize> = (0..week.len())
                .filter(|&k| local[k].0.date() == *day)
                .collect();
            let refs: Vec<&Meeting> = of_day.iter().map(|&k| &week[k]).collect();
            for (j, lane, lanes_n) in lanes(&refs) {
                let k = of_day[j];
                let m = &week[k];
                let (a, b) = &local[k];
                let y0 = y_of(a);
                let y1 = if b.date() > a.date() {
                    top + hours * HOUR
                } else {
                    y_of(b)
                }
                .max(y0 + 20.);
                let lane_w = (column - 6.) / lanes_n as f32;
                let block = Rect::from_min_max(
                    pos2(x + 3. + lane_w * lane as f32, y0 + 1.),
                    pos2(x + 3. + lane_w * (lane + 1) as f32 - 2., y1 - 1.),
                );
                let id = ui.scope_id().with(("reunion", &m.uid, m.start_utc_ms));
                let response = ui
                    .interact(block, id, Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                let past = m.end_utc_ms < now;
                let chosen =
                    selected.is_some_and(|s| s.uid == m.uid && s.start_utc_ms == m.start_utc_ms);
                let fade = if past { 0.55 } else { 1. };
                let fill = if chosen {
                    p.accent
                } else if response.hovered() {
                    p.accent_soft.gamma_multiply(fade).gamma_multiply(1.15)
                } else {
                    p.accent_soft.gamma_multiply(fade)
                };
                painter.rect_filled(block, 6., fill);
                if !chosen {
                    painter.rect_filled(
                        Rect::from_min_size(block.min, vec2(3., block.height())),
                        egui::CornerRadius {
                            nw: 6,
                            sw: 6,
                            ne: 0,
                            se: 0,
                        },
                        p.accent.gamma_multiply(fade),
                    );
                }
                let ink = if chosen {
                    p.paper
                } else {
                    p.ink.gamma_multiply(fade)
                };
                let clip = painter.with_clip_rect(block.shrink2(vec2(6., 2.)));
                let mut line = block.top() + 3.;
                if block.height() >= 34. {
                    let mut time = hhmm(a);
                    if m.attachments.iter().any(|d| d.is_gemini_notes()) {
                        time.push_str(" · notes");
                    }
                    clip.text(
                        pos2(block.left() + 8., line),
                        Align2::LEFT_TOP,
                        time,
                        FontId::proportional(11.),
                        if chosen { p.paper } else { p.muted },
                    );
                    line += 14.;
                }
                if block.height() < 34. {
                    // Réunion courte : titre sur une ligne, centré dans le bloc.
                    let galley = ui.painter().layout_no_wrap(
                        m.title.clone(),
                        FontId::proportional(11.5),
                        ink,
                    );
                    let y = block.center().y - galley.size().y / 2.;
                    clip.galley(pos2(block.left() + 8., y), galley, ink);
                } else {
                    let galley = ui.painter().layout(
                        m.title.clone(),
                        FontId::proportional(12.5),
                        ink,
                        block.width() - 12.,
                    );
                    clip.galley(pos2(block.left() + 8., line), galley, ink);
                }
                if response
                    .on_hover_text(format!("{} · {}", hhmm(a), m.title))
                    .clicked()
                {
                    action = Some(Action::Select(
                        (!chosen).then(|| (m.uid.clone(), m.start_utc_ms)),
                    ));
                }
            }
        }

        // Heure courante.
        if let Some(i) = days.iter().position(|d| *d == today) {
            let z = zoned(now, tz);
            if z.hour() >= first && z.hour() < last {
                let y = y_of(&z);
                let x = rect.left() + GUTTER + column * i as f32;
                painter.circle_filled(pos2(x, y), 4., p.signal);
                painter.line_segment(
                    [pos2(x, y), pos2(x + column, y)],
                    Stroke::new(1.5, p.signal),
                );
            }
        }
    });
    action
}

/// Liste par jour, pour une fenêtre étroite.
fn week_list(
    ui: &mut egui::Ui,
    days: &[Date],
    week: &[Meeting],
    tz: &TimeZone,
    now: i64,
) -> Option<Action> {
    let p = theme::palette(ui.ctx());
    let mut action = None;
    let mut any = false;
    for (i, day) in days.iter().enumerate() {
        let of_day: Vec<&Meeting> = week
            .iter()
            .filter(|m| zoned(m.start_utc_ms, tz).date() == *day)
            .collect();
        if of_day.is_empty() {
            continue;
        }
        any = true;
        ui.add_space(8.);
        ui.label(
            RichText::new(format!("{} {} {}", clock::day(i), day.day(), month(*day)))
                .small()
                .strong()
                .color(p.muted),
        );
        for m in of_day {
            let text = format!("{}  {}", hhmm(&zoned(m.start_utc_ms, tz)), m.title);
            let color = if m.end_utc_ms < now { p.muted } else { p.ink };
            if ui
                .add(egui::Button::new(RichText::new(text).color(color)).frame(false))
                .clicked()
            {
                action = Some(Action::Select(Some((m.uid.clone(), m.start_utc_ms))));
            }
        }
    }
    if !any {
        ui.label(
            RichText::new(t!(
                "Aucune réunion cette semaine.",
                "No meetings this week."
            ))
            .color(p.muted),
        );
    }
    action
}

/// Fiche d'une réunion : actions, documents, participants, description.
fn meeting_card(
    ui: &mut egui::Ui,
    m: &Meeting,
    tz: &TimeZone,
    now: i64,
    linked: Option<&carnet_core::NoteId>,
) -> Option<Action> {
    let p = theme::palette(ui.ctx());
    let mut action = None;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1., p.rule))
        .corner_radius(17.)
        .inner_margin(18.)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(&m.title).font(theme::title(ui, 22.))).wrap(),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if super::icons::icon_button(ui, Icon::Close, t!("Fermer", "Close")).clicked() {
                        action = Some(Action::Select(None));
                    }
                });
            });
            ui.label(
                RichText::new(when_long(m, tz))
                    .size(theme::SECONDARY)
                    .color(p.muted),
            );
            if let Some(place) = m.location.as_deref().filter(|l| !l.starts_with("https://")) {
                ui.label(RichText::new(place).size(theme::SECONDARY).color(p.muted));
            }
            ui.add_space(12.);
            ui.horizontal_wrapped(|ui| {
                if let Some(url) = &m.conference {
                    let label = if url.contains("meet.google.com") {
                        t!("Rejoindre Google Meet", "Join Google Meet")
                    } else {
                        t!("Rejoindre la visio", "Join the meeting")
                    };
                    if ui
                        .add(theme::primary(ui, label))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(url)
                        .clicked()
                    {
                        action = Some(Action::Link(url.clone()));
                    }
                }
                if let Some(note) = linked {
                    if ui
                        .add(theme::secondary(ui, t!("Ouvrir la note", "Open note")))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        action = Some(Action::Open(note.clone()));
                    }
                } else {
                    let label = if m.end_utc_ms < now {
                        t!("Créer une note", "Create a note")
                    } else {
                        t!("Préparer la note", "Prepare note")
                    };
                    if ui
                        .add(theme::secondary(ui, label))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        action = Some(Action::Prepare(m.clone()));
                    }
                }
            });

            let mut documents: Vec<&crate::agenda::Attachment> = m.attachments.iter().collect();
            documents.sort_by_key(|d| !d.is_gemini_notes());
            if !documents.is_empty() {
                section(ui, "Documents");
                for doc in documents {
                    let mut text = RichText::new(format!("      {}", doc.title)).size(theme::UI);
                    if doc.is_gemini_notes() {
                        text = text.strong();
                    }
                    let button = ui.add(egui::Button::new(text).frame(false));
                    let center = button.rect.left_center() + vec2(9., 0.);
                    super::icons::draw(ui.painter(), Icon::Note, center, 16., p.muted);
                    if button
                        .on_hover_text(&doc.url)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        action = Some(Action::Link(doc.url.clone()));
                    }
                }
            }

            if !m.attendees.is_empty() {
                section(ui, &format!("Participants · {}", m.attendees.len()));
                let names: Vec<&str> = m.attendees.iter().take(12).map(String::as_str).collect();
                let more = m.attendees.len().saturating_sub(names.len());
                let mut text = names.join(", ");
                if more > 0 {
                    text.push_str(&tf!(" et {more} autres", " and {more} more"));
                }
                ui.label(RichText::new(text).size(theme::SECONDARY).color(p.muted));
            }

            if let Some(description) = &m.description {
                section(ui, "Description");
                ui.add(
                    egui::Label::new(RichText::new(description).size(theme::SECONDARY))
                        .selectable(true)
                        .wrap(),
                );
                let links: Vec<String> = crate::agenda::links_in(description)
                    .into_iter()
                    .filter(|l| Some(l) != m.conference.as_ref())
                    .filter(|l| !m.attachments.iter().any(|d| &d.url == l))
                    .collect();
                if !links.is_empty() {
                    section(ui, t!("Liens", "Links"));
                    for link in links {
                        let short: String = link
                            .trim_start_matches("https://")
                            .chars()
                            .take(48)
                            .collect();
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("↗  {short}"))
                                        .size(theme::SECONDARY)
                                        .color(p.accent),
                                )
                                .frame(false),
                            )
                            .on_hover_text(&link)
                            .clicked()
                        {
                            action = Some(Action::Link(link));
                        }
                    }
                }
            }
        });
    action
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(14.);
    ui.label(
        RichText::new(title)
            .size(theme::SMALL)
            .strong()
            .color(theme::palette(ui.ctx()).muted),
    );
    ui.add_space(2.);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(start_min: i64, end_min: i64) -> Meeting {
        Meeting {
            uid: format!("{start_min}"),
            start_utc_ms: start_min * 60_000,
            end_utc_ms: end_min * 60_000,
            ..Default::default()
        }
    }

    #[test]
    fn reunions_qui_se_chevauchent_cote_a_cote() {
        let all = [m(0, 60), m(30, 90), m(120, 150), m(60, 90)];
        let refs: Vec<&Meeting> = all.iter().collect();
        let mut got = lanes(&refs);
        got.sort();
        // 0 et 1 se chevauchent, 3 reprend la colonne libérée par 0, 2 est seule.
        assert_eq!(got, [(0, 0, 2), (1, 1, 2), (2, 0, 1), (3, 0, 2)]);
    }

    #[test]
    fn libelle_de_semaine() {
        let d = |y, mo, da| Date::new(y, mo, da).unwrap();
        assert_eq!(week_label(d(2026, 12, 21)), "21 – 27 décembre 2026");
        assert_eq!(week_label(d(2026, 11, 30)), "30 novembre – 6 décembre 2026");
        assert_eq!(
            week_label(d(2026, 12, 28)),
            "28 décembre 2026 – 3 janvier 2027"
        );
    }
}
