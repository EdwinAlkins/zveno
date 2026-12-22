//! B02 · Prochaines réunions de l'agenda, réglage du lien et préparation d'une note.
use super::{Carnet, Request, clock, theme};
use crate::agenda::{AgendaError, Meeting, Watcher};
use carnet_core::{t, tf};
use eframe::egui::{self, RichText};

/// Heure locale `HH:MM` et jour lisible d'un instant.
fn when(utc_ms: i64) -> String {
    let offset = clock::local_offset_minutes(utc_ms);
    let minutes = (utc_ms.div_euclid(60_000) + i64::from(offset)).rem_euclid(1440);
    let now = super::now_ms();
    let today = clock::local_day(now, clock::local_offset_minutes(now));
    let tomorrow = clock::local_day(now + 86_400_000, clock::local_offset_minutes(now));
    let day = clock::local_day(utc_ms, offset);
    let label = if day == today {
        String::new()
    } else if day == tomorrow {
        t!("demain ", "tomorrow ").into()
    } else {
        format!("{day} ")
    };
    format!("{label}{:02}:{:02}", minutes / 60, minutes % 60)
}

pub(super) fn error_text(error: AgendaError) -> &'static str {
    match error {
        AgendaError::Link => t!("Lien absent ou non HTTPS.", "Missing or non-HTTPS link."),
        AgendaError::Fetch => t!(
            "Agenda injoignable pour l’instant. Nouvel essai dans 10 min.",
            "Calendar unreachable for now. Trying again in 10 min."
        ),
        AgendaError::Refused => {
            t!(
                "Google refuse ce lien. Collez l’adresse secrète (…/private-…/basic.ics), pas l’adresse publique.",
                "Google rejected this link. Paste the secret address (…/private-…/basic.ics), not the public one."
            )
        }
        AgendaError::TooLarge => {
            t!(
                "Agenda trop volumineux (8 Mio au plus). Importez plutôt un export.",
                "Calendar too large (8 MiB at most). Import an export instead."
            )
        }
        AgendaError::Format => t!(
            "Le lien ne renvoie pas un agenda iCal.",
            "The link does not return an iCal calendar."
        ),
    }
}

/// L08 · Préférence du poste, coupée par défaut.
pub const DETAILS_KEY: &str = "participants_note";
/// Une invitation d'entreprise peut compter des centaines de personnes.
const NAMES: usize = 30;

/// Date, heure et participants, en tête de la note préparée. Texte privé comme toute la
/// note : la synthèse ne le lit pas.
fn details(m: &Meeting) -> String {
    let clock = |utc_ms: i64| {
        let offset = clock::local_offset_minutes(utc_ms);
        let minutes = (utc_ms.div_euclid(60_000) + i64::from(offset)).rem_euclid(1440);
        format!("{:02}:{:02}", minutes / 60, minutes % 60)
    };
    let day = clock::local_day(m.start_utc_ms, clock::local_offset_minutes(m.start_utc_ms));
    let mut text = format!("{day} · {}", clock(m.start_utc_ms));
    if m.end_utc_ms > m.start_utc_ms {
        text.push_str(&format!(" – {}", clock(m.end_utc_ms)));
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
        text.push_str(&format!("Participants · {}", names[..shown].join(", ")));
        if names.len() > shown {
            text.push_str(&tf!(" et {} autres", " and {} more", names.len() - shown));
        }
        text.push('\n');
    }
    text.push('\n');
    text
}

impl Carnet {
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
        let p = theme::palette(ui.ctx());
        ui.label(
            RichText::new(t!("Prochaines réunions", "Upcoming meetings"))
                .size(super::theme::SMALL)
                .color(p.muted),
        );
        let mut chosen = None;
        for meeting in next {
            let text = format!("{}  {}", when(meeting.start_utc_ms), meeting.title);
            if ui
                .add(
                    egui::Button::new(RichText::new(text).size(super::theme::SECONDARY))
                        .frame(false),
                )
                .on_hover_text(t!(
                    "Préparer la note de cette réunion",
                    "Prepare the note for this meeting"
                ))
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
        let p = theme::palette(ui.ctx());
        theme::section(
            ui,
            t!("Agenda", "Calendar"),
            t!(
                "Collez l’« adresse secrète au format iCal » de Google Agenda (Paramètres de l’agenda → Intégrer l’agenda). Zveno la lit en lecture seule et vous prévient 2 minutes avant chaque réunion.",
                "Paste the “Secret address in iCal format” from Google Calendar (Calendar settings → Integrate calendar). Zveno only reads it, and notifies you 2 minutes before each meeting."
            ),
        );
        self.agenda_link_row(ui);
        ui.add_space(14.);
        theme::section(
            ui,
            t!("Ou importer un export", "Or import an export"),
            t!(
                "Si votre organisation désactive l’adresse secrète : Google Agenda → Paramètres → Importer et exporter → Exporter, puis choisissez l’archive .zip téléchargée. Zveno en garde une copie privée. Réimportez de temps en temps pour voir les nouvelles réunions : celles d’avant le début du nouvel export sont conservées, jusqu’à ce que vous retiriez l’export.",
                "If your organization disables the secret address: Google Calendar → Settings → Import & export → Export, then choose the downloaded .zip archive. Zveno keeps a private copy. Import again from time to time to see new meetings: those from before the start of the new export are kept until you remove the export."
            ),
        );
        self.agenda_import_row(ui);
        if let Some(agenda) = &self.agenda {
            let view = agenda.view();
            let line = match (view.linked, view.error, view.imported_utc_ms) {
                (false, _, _) => t!("Aucun agenda branché.", "No calendar connected.").to_owned(),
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
                    let count = tf!(
                        "{soon} réunion(s) dans les prochaines 36 h",
                        "{soon} meeting(s) in the next 36 h"
                    );
                    match imported.map(|t| (super::now_ms() - t) / 86_400_000) {
                        None => tf!("Lien iCal · {count}.", "iCal link · {count}."),
                        Some(0) => tf!(
                            "Export importé aujourd’hui · {count}.",
                            "Export imported today · {count}."
                        ),
                        Some(days @ 1..7) => tf!(
                            "Export importé il y a {days} j · {count}.",
                            "Export imported {days} d ago · {count}."
                        ),
                        Some(days) => tf!(
                            "Export importé il y a {days} j · {count}. Réimportez pour voir les nouvelles réunions.",
                            "Export imported {days} d ago · {count}. Import again to see new meetings."
                        ),
                    }
                }
            };
            ui.label(
                RichText::new(line)
                    .size(super::theme::SECONDARY)
                    .color(p.muted),
            );
        }
        if let Some(status) = &self.agenda_status {
            ui.label(RichText::new(status).size(super::theme::SECONDARY));
        }
        ui.add_space(14.);
        theme::section(
            ui,
            t!("Notes de réunion", "Meeting notes"),
            t!(
                "La date, l’heure et les participants sont copiés en haut de la note préparée depuis l’agenda. Ils restent sur ce poste : ni la synthèse ni les questions ne lisent ce texte.",
                "The date, time and participants are copied to the top of notes prepared from the calendar. They stay on this computer: neither summaries nor questions read this text."
            ),
        );
        if super::theme::checkbox(
            ui,
            true,
            &mut self.meeting_details,
            t!(
                "Ajouter les participants à la note",
                "Add participants to the note"
            ),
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
                ui.label(
                    RichText::new(t!(
                        "Un lien est rangé dans le trousseau.",
                        "A link is stored in the keyring."
                    ))
                    .size(theme::UI),
                );
                if ui
                    .add(super::theme::secondary(
                        ui,
                        t!("Supprimer le lien", "Remove link"),
                    ))
                    .clicked()
                    && let Err(e) = self.send(Request::DeleteAgendaLink)
                {
                    self.agenda_status = Some(e);
                }
            });
            if let Some(e) = view.link_error {
                let relay = if view.error.is_none() {
                    t!(
                        " L’export importé est utilisé à la place.",
                        " The imported export is used instead."
                    )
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
                .add_enabled(
                    valid,
                    super::theme::primary(ui, t!("Ranger le lien", "Store link")),
                )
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
                    let mut line = tf!(
                        "Export importé · {} réunion(s) dans les 36 h",
                        "Export imported · {} meeting(s) in the next 36 h",
                        done.soon
                    );
                    if done.kept > 0 {
                        line.push_str(&tf!(
                            " · {} réunion(s) passée(s) conservée(s)",
                            " · {} past meeting(s) kept",
                            done.kept
                        ));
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
                t!("Choix du fichier…", "Choosing a file…")
            } else {
                t!("Importer un export…", "Import an export…")
            };
            if ui
                .add_enabled(!busy, super::theme::primary(ui, label))
                .clicked()
            {
                self.start_agenda_import(ui.ctx(), dir.clone());
            }
            if imported && !busy && ui.button(t!("Retirer l’export", "Remove export")).clicked() {
                self.agenda_status = crate::agenda_file::remove(&dir).err().map(|_| {
                    t!(
                        "Copie de l’agenda impossible à retirer.",
                        "Could not remove the calendar copy."
                    )
                    .into()
                });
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
