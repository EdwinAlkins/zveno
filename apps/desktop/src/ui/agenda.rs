//! B02 · Prochaines réunions de l'agenda, réglage du lien et préparation d'une note.
use super::{Request, Zveno, clock, theme};
use crate::agenda::{AgendaError, Meeting, Watcher};
use eframe::egui::{self, RichText};
use zveno_i18n::tr;

/// Heure locale `HH:MM` et jour lisible d'un instant.
fn when(utc_ms: i64) -> String {
    let offset = clock::local_offset_minutes(utc_ms);
    let now = super::now_ms();
    let today = clock::local_day(now, clock::local_offset_minutes(now));
    let tomorrow = clock::local_day(now + 86_400_000, clock::local_offset_minutes(now));
    let day = clock::local_day(utc_ms, offset);
    let label = if day == today {
        String::new()
    } else if day == tomorrow {
        tr!("calendar-tomorrow").into()
    } else {
        format!("{day} ")
    };
    format!("{label}{}", clock::local_time(utc_ms, offset))
}

pub(super) fn error_text(error: AgendaError) -> &'static str {
    match error {
        AgendaError::Link => tr!("calendar-error-link"),
        AgendaError::Fetch => tr!("calendar-error-fetch"),
        AgendaError::Refused => {
            tr!("calendar-error-refused")
        }
        AgendaError::TooLarge => {
            tr!("calendar-error-too-large")
        }
        AgendaError::Format => tr!("calendar-error-format"),
    }
}

/// L08 · Préférence du poste, coupée par défaut.
pub const DETAILS_KEY: &str = "participants_note";
/// Une invitation d'entreprise peut compter des centaines de personnes.
const NAMES: usize = 30;

/// Date, heure et participants, en tête de la note préparée. Texte privé comme toute la
/// note : la synthèse ne le lit pas.
fn details(m: &Meeting) -> String {
    let time = |utc_ms| clock::local_time(utc_ms, clock::local_offset_minutes(utc_ms));
    let day = clock::local_day(m.start_utc_ms, clock::local_offset_minutes(m.start_utc_ms));
    let mut text = format!("{day} · {}", time(m.start_utc_ms));
    if m.end_utc_ms > m.start_utc_ms {
        text.push_str(&format!(" – {}", time(m.end_utc_ms)));
    }
    text.push('\n');
    // Un nom vient d'un tiers : une seule ligne, longueur bornée.
    let names: Vec<String> = m
        .attendees
        .iter()
        .map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|n| !n.is_empty())
        .map(|n| n.chars().take(80).collect())
        .collect();
    if !names.is_empty() {
        let shown = names.len().min(NAMES);
        text.push_str(&format!(
            "{} · {}",
            tr!("participants"),
            names[..shown].join(", ")
        ));
        if names.len() > shown {
            text.push_str(&tr!(
                "note-more-attendees",
                count = (names.len() - shown).to_string()
            ));
        }
        text.push('\n');
    }
    text.push('\n');
    text
}

impl Zveno {
    /// Lien enregistré ou supprimé : relire l'agenda, ou dire pourquoi rien n'a changé.
    pub(super) fn agenda_link_changed(&mut self, result: Result<(), String>, done: &str) {
        if result.is_ok()
            && let Some(agenda) = &self.agenda
        {
            agenda.reload();
        }
        self.agenda_status = Some(result.map_or_else(|e| e, |()| done.to_owned()));
    }

    /// Branche la lecture de l'agenda, démarrée par l'application.
    pub fn attach_agenda(&mut self, watcher: Watcher) {
        self.agenda = Some(watcher);
    }

    /// État de l'agenda, pour les essais.
    pub fn agenda_view(&self) -> Option<crate::agenda::AgendaView> {
        self.agenda.as_ref().map(Watcher::view)
    }

    /// Réunions choisies depuis une notification.
    pub(super) fn agenda_events(&mut self, ctx: &egui::Context) {
        let chosen: Vec<Meeting> = self
            .agenda
            .as_ref()
            .map(|a| a.prepare.try_iter().collect())
            .unwrap_or_default();
        for meeting in chosen {
            self.prepare_meeting(&meeting);
            super::window::show(ctx);
        }
    }

    /// Nouvelle note au titre de la réunion, puis fenêtre de choix des sources. Rien ne
    /// démarre sans confirmation.
    pub fn prepare_meeting(&mut self, meeting: &Meeting) {
        // Note déjà reliée à cette réunion : l'ouvrir plutôt qu'en créer une autre.
        if let Some(note) = self.note_for_meeting(meeting) {
            self.open(&note);
            return;
        }
        if !self.prepare_note(Some(meeting.title.clone())) {
            return;
        }
        if let Some(note) = self.open_note().cloned() {
            self.link_note(&note, Some(crate::agenda::MeetingLink::of(meeting)));
        }
        if self.meeting_details {
            self.edit(details(meeting), std::time::Instant::now());
        }
        // L04 · Gabarit retenu pour cette réunion récurrente, sinon celui du poste.
        self.reading.template = self.templates.for_meeting(&meeting.uid);
        self.reading.meeting = Some(meeting.uid.clone());
    }

    /// Les trois prochaines réunions, dans la barre latérale.
    pub(super) fn upcoming_meetings(&mut self, ui: &mut egui::Ui) {
        let Some(agenda) = &self.agenda else { return };
        let view = agenda.view();
        let now = super::now_ms();
        let next: Vec<Meeting> = view
            .meetings
            .iter()
            .filter(|m| m.end_utc_ms.max(m.start_utc_ms + 5 * 60_000) > now)
            .take(3)
            .cloned()
            .collect();
        if next.is_empty() {
            return;
        }
        theme::muted(ui, tr!("calendar-upcoming"), theme::SMALL);
        let mut chosen = None;
        for meeting in next {
            let text = format!("{}  {}", when(meeting.start_utc_ms), meeting.title);
            if ui
                .add(
                    egui::Button::new(RichText::new(text).size(super::theme::SECONDARY))
                        .frame(false),
                )
                .on_hover_text(tr!("calendar-prepare"))
                .clicked()
            {
                chosen = Some(meeting);
            }
        }
        if let Some(meeting) = chosen {
            self.prepare_meeting(&meeting);
        }
        ui.add_space(8.);
    }

    /// Réglage du lien iCal secret dans la page Réglages.
    pub(super) fn agenda_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(ui, tr!("calendar-title"), tr!("calendar-help"));
        self.agenda_link_row(ui);
        ui.add_space(14.);
        theme::section(
            ui,
            tr!("calendar-import-title"),
            tr!("calendar-import-help"),
        );
        self.agenda_import_row(ui);
        if let Some(agenda) = &self.agenda {
            let view = agenda.view();
            let line = match (view.linked, view.error, view.imported_utc_ms) {
                (false, _, _) => tr!("calendar-none").to_owned(),
                (true, Some(e), _) => error_text(e).to_owned(),
                (true, None, imported) => {
                    let now = super::now_ms();
                    let soon = view
                        .meetings
                        .iter()
                        .filter(|m| {
                            m.start_utc_ms >= now - 5 * 60_000
                                && m.start_utc_ms <= now + crate::agenda::HORIZON_MS
                        })
                        .count();
                    let count = tr!("calendar-soon", soon = soon);
                    match imported.map(|t| (super::now_ms() - t) / 86_400_000) {
                        None => tr!("calendar-status-link", count = count),
                        Some(0) => tr!("calendar-status-imported-today", count = count),
                        Some(days @ 1..7) => {
                            tr!("calendar-status-imported", days = days, count = count)
                        }
                        Some(days) => {
                            tr!("calendar-status-imported-old", days = days, count = count)
                        }
                    }
                }
            };
            theme::muted(ui, line, theme::SECONDARY);
        }
        if let Some(status) = &self.agenda_status {
            ui.label(RichText::new(status).size(super::theme::SECONDARY));
        }
        ui.add_space(14.);
        theme::section(ui, tr!("calendar-note-title"), tr!("calendar-note-help"));
        if super::theme::checkbox(
            ui,
            true,
            &mut self.meeting_details,
            tr!("calendar-add-participants"),
        )
        .changed()
        {
            let value = if self.meeting_details { "oui" } else { "non" };
            self.save_preference(DETAILS_KEY, value);
        }
    }

    fn agenda_link_row(&mut self, ui: &mut egui::Ui) {
        let view = self.agenda.as_ref().map(|a| a.view()).unwrap_or_default();
        if view.link {
            let p = theme::palette(ui.ctx());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(tr!("calendar-link-stored")).size(theme::UI));
                if ui
                    .add(super::theme::secondary(ui, tr!("calendar-link-remove")))
                    .clicked()
                    && let Err(e) = self.send(Request::DeleteAgendaLink)
                {
                    self.agenda_status = Some(e);
                }
            });
            if let Some(e) = view.link_error {
                let relay = if view.error.is_none() {
                    tr!("calendar-import-used")
                } else {
                    ""
                };
                ui.colored_label(p.signal, format!("{}{relay}", error_text(e)));
            }
            ui.add_space(6.);
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.agenda_link)
                    .password(true)
                    .hint_text("https://calendar.google.com/calendar/ical/…/basic.ics")
                    .desired_width(360.),
            );
            let valid = self.agenda_link.trim().starts_with("https://");
            if ui
                .add_enabled(valid, super::theme::primary(ui, tr!("calendar-link-store")))
                .clicked()
            {
                let link = std::mem::take(&mut self.agenda_link);
                let request = Request::SaveAgendaLink(crate::inference::Secret::new(
                    link.trim().as_bytes().to_vec(),
                ));
                if let Err(e) = self.send(request) {
                    self.agenda_status = Some(e);
                }
            }
        });
    }

    fn agenda_import_row(&mut self, ui: &mut egui::Ui) {
        let Some(dir) = self.data_dir.clone() else {
            return;
        };
        if let Some(done) = self
            .agenda_import
            .as_ref()
            .and_then(|rx| rx.try_recv().ok())
        {
            self.agenda_import = None;
            match &done {
                Ok(None) => {}
                Ok(Some(done)) => {
                    crate::log::info("agenda.import", &[("conservees", done.kept.into())])
                }
                Err(_) => crate::log::warn("agenda.import_refuse", &[]),
            }
            self.agenda_status = match done {
                Ok(None) => None,
                Ok(Some(done)) => {
                    let mut line = tr!("calendar-imported", count = done.soon);
                    if done.kept > 0 {
                        line.push_str(&tr!("calendar-imported-kept", count = done.kept));
                    }
                    Some(line + ".")
                }
                Err(e) => Some(e),
            };
            if let Some(agenda) = &self.agenda {
                agenda.reload();
            }
        }
        let busy = self.agenda_import.is_some();
        let imported = crate::agenda_file::path(&dir).exists();
        ui.horizontal(|ui| {
            let label = if busy {
                tr!("calendar-import-choosing")
            } else {
                tr!("calendar-import")
            };
            if ui
                .add_enabled(!busy, super::theme::primary(ui, label))
                .clicked()
            {
                self.start_agenda_import(ui.ctx(), dir.clone());
            }
            if imported && !busy && ui.button(tr!("calendar-import-remove")).clicked() {
                self.agenda_status = crate::agenda_file::remove(&dir)
                    .err()
                    .map(|_| tr!("calendar-import-remove-failed").into());
                if let Some(agenda) = &self.agenda {
                    agenda.reload();
                }
            }
        });
        if busy {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// Sélecteur de fichiers puis copie, hors de l'interface : le choix peut durer.
    fn start_agenda_import(&mut self, ctx: &egui::Context, dir: std::path::PathBuf) {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let started = std::thread::Builder::new()
            .name("import-agenda".into())
            .spawn(move || {
                let result = crate::agenda_file::pick().and_then(|chosen| match chosen {
                    None => Ok(None),
                    Some(path) => {
                        crate::agenda_file::import(&path, &dir, super::now_ms()).map(Some)
                    }
                });
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        if started.is_ok() {
            self.agenda_import = Some(rx);
            self.agenda_status = None;
        }
    }
}
