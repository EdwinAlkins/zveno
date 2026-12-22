//! B06 · Note reliée à une réunion de l'agenda, et suppression d'une note. Le lien garde
//! l'identifiant, le titre et l'heure de la réunion : il est retrouvé après un nouvel import.
use carnet_core::{t, tf};
use std::collections::BTreeMap;

use super::{Carnet, Request, theme};
use crate::agenda::{Meeting, MeetingLink, suggestions};
use crate::storage::Erasure;
use carnet_core::NoteId;
use eframe::egui::{self, RichText};

#[derive(Default)]
pub(super) struct State {
    pub(super) links: BTreeMap<NoteId, MeetingLink>,
    /// Note dont la suppression attend confirmation.
    deleting: Option<NoteId>,
}

impl State {
    pub(super) fn new(links: Vec<(NoteId, MeetingLink)>) -> Self {
        Self {
            links: links.into_iter().collect(),
            deleting: None,
        }
    }
}

/// Libellé court d'une réunion : jour, heure et titre.
pub(super) fn meeting_label(start_utc_ms: i64, title: &str) -> String {
    let tz = jiff::tz::TimeZone::system();
    let at = jiff::Timestamp::from_millisecond(start_utc_ms)
        .unwrap_or(jiff::Timestamp::UNIX_EPOCH)
        .to_zoned(tz);
    let day = super::clock::short_day(at.weekday().to_monday_zero_offset() as usize);
    format!(
        "{day} {} · {:02}:{:02} · {title}",
        at.day(),
        at.hour(),
        at.minute()
    )
}

impl Carnet {
    fn meetings(&self) -> std::sync::Arc<[Meeting]> {
        self.agenda
            .as_ref()
            .map(|a| a.view().meetings)
            .unwrap_or_default()
    }

    /// Relie la note à la réunion, ou la délie.
    pub(super) fn link_note(&mut self, note: &NoteId, link: Option<MeetingLink>) {
        match &link {
            Some(l) => self.links.links.insert(note.clone(), l.clone()),
            None => self.links.links.remove(note),
        };
        if let Err(e) = self.send(Request::LinkMeeting {
            note: note.clone(),
            link,
        }) {
            self.errors.push(e);
        }
    }

    /// Réunion reliée à la note : le lien enregistré et la réunion retrouvée dans l'agenda.
    pub(super) fn linked_meeting(&self, note: &NoteId) -> Option<(MeetingLink, Option<Meeting>)> {
        let link = self.links.links.get(note)?.clone();
        let found = link.resolve(&self.meetings()).cloned();
        Some((link, found))
    }

    /// Note reliée à cette réunion, s'il y en a une.
    pub(super) fn note_for_meeting(&self, meeting: &Meeting) -> Option<NoteId> {
        let meetings = self.meetings();
        self.links
            .links
            .iter()
            .find(|(note, link)| {
                self.entries.iter().any(|e| &e.id == *note)
                    && link.resolve(&meetings).is_some_and(|m| {
                        m.uid == meeting.uid && m.start_utc_ms == meeting.start_utc_ms
                    })
            })
            .map(|(note, _)| note.clone())
    }

    /// Choix d'une réunion pour la note : les plus probables d'abord, puis « Délier ».
    pub(super) fn meeting_menu(&mut self, ui: &mut egui::Ui, note: &NoteId) {
        let Some(entry) = self.entries.iter().find(|e| &e.id == note) else {
            return;
        };
        let meetings = self.meetings();
        let found = suggestions(&entry.title, entry.utc_ms, &meetings);
        let mut chosen = None;
        if found.is_empty() {
            ui.label(
                RichText::new(if self.agenda.is_some() {
                    t!(
                        "Aucune réunion dans l’agenda autour de cette note.",
                        "No meeting in the calendar around this note."
                    )
                } else {
                    t!("Aucun agenda branché.", "No calendar connected.")
                })
                .size(theme::SECONDARY),
            );
        }
        for m in found {
            if ui.button(meeting_label(m.start_utc_ms, &m.title)).clicked() {
                chosen = Some(Some(MeetingLink::of(m)));
            }
        }
        if self.links.links.contains_key(note) {
            ui.separator();
            if ui
                .button(t!("Délier la réunion", "Unlink meeting"))
                .clicked()
            {
                chosen = Some(None);
            }
        }
        if let Some(link) = chosen {
            self.link_note(note, link);
            ui.close();
        }
    }

    /// Pastille de l'en-tête de la note : réunion reliée (clic : la montrer dans l'agenda,
    /// clic droit : changer), ou « Relier à une réunion ».
    pub(super) fn meeting_chip(&mut self, ui: &mut egui::Ui, note: &NoteId) {
        let p = theme::palette(ui.ctx());
        let linked = self.linked_meeting(note);
        let text = match &linked {
            Some((link, found)) => {
                let (start, title) = found
                    .as_ref()
                    .map_or((link.start_utc_ms, &link.title), |m| {
                        (m.start_utc_ms, &m.title)
                    });
                meeting_label(start, title)
            }
            None => t!("Relier à une réunion", "Link to a meeting").to_owned(),
        };
        let button = egui::Button::new(
            RichText::new(text)
                .size(theme::SECONDARY)
                .color(if linked.is_some() { p.ink } else { p.muted }),
        )
        .fill(egui::Color32::TRANSPARENT)
        .stroke(egui::Stroke::new(1., p.rule))
        .corner_radius(15.);
        let response = ui
            .add(button)
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        match linked {
            Some((_, Some(meeting))) => {
                let response = response.on_hover_text(t!(
                    "Voir la réunion · clic droit pour changer",
                    "View meeting · right-click to change"
                ));
                if response.clicked() {
                    self.show_meeting(&meeting);
                }
                response.context_menu(|ui| self.meeting_menu(ui, note));
            }
            Some((_, None)) => {
                let response = response.on_hover_text(t!(
                    "Réunion absente de l’agenda importé · clic pour changer",
                    "Meeting not in the imported calendar · click to change"
                ));
                egui::Popup::menu(&response).show(|ui| self.meeting_menu(ui, note));
            }
            None => {
                egui::Popup::menu(&response).show(|ui| self.meeting_menu(ui, note));
            }
        }
    }

    /// Menu du clic droit sur une note de la liste.
    pub(super) fn note_context_menu(&mut self, response: &egui::Response, note: &NoteId) {
        response.context_menu(|ui| {
            ui.menu_button(t!("Relier à une réunion", "Link to a meeting"), |ui| {
                self.meeting_menu(ui, note)
            });
            ui.separator();
            if ui
                .button(t!("Supprimer la note…", "Delete note…"))
                .clicked()
            {
                self.links.deleting = Some(note.clone());
                ui.close();
            }
        });
    }

    /// Confirmation de suppression : la note, son verbatim et ses propositions.
    pub(super) fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(note) = self.links.deleting.clone() else {
            return;
        };
        let Some(entry) = self.entries.iter().find(|e| e.id == note).cloned() else {
            self.links.deleting = None;
            return;
        };
        let p = theme::palette(ctx);
        let capturing = self.capturing_into(&entry.session);
        let mut close = false;
        let mut confirm = false;
        egui::Modal::new(egui::Id::unique("supprimer-note")).show(ctx, |ui| {
            ui.set_width(380.);
            let title = if entry.title.trim().is_empty() {
                t!("Sans titre", "Untitled")
            } else {
                entry.title.as_str()
            };
            ui.label(RichText::new(tf!("Supprimer « {title} » ?", "Delete “{title}”?")).font(theme::title(ui, 20.)));
            ui.add_space(6.);
            ui.label(
                RichText::new(
                    t!("La note, son verbatim et ses propositions sont effacés de ce poste. Les sauvegardes déjà faites ne changent pas.", "The note, its transcript and its suggestions are erased from this computer. Existing backups are not affected."),
                )
                .size(theme::SECONDARY)
                .color(p.muted),
            );
            if capturing {
                ui.add_space(6.);
                ui.colored_label(p.signal, t!("Arrêtez d’abord l’enregistrement de cette note.", "Stop recording this note first."));
            }
            ui.add_space(12.);
            ui.horizontal(|ui| {
                close = ui.button(t!("Annuler", "Cancel")).clicked();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    confirm = ui
                        .add_enabled(
                            !capturing,
                            egui::Button::new(RichText::new(t!("Supprimer", "Delete")).color(p.paper))
                                .fill(p.signal),
                        )
                        .clicked();
                });
            });
            close |= ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        if confirm {
            match self.send(Request::Erase {
                session: entry.session.clone(),
                mode: Erasure::Session,
                now_utc_ms: super::now_ms(),
            }) {
                Ok(()) => {
                    self.links.links.remove(&note);
                }
                Err(e) => self.errors.push(e),
            }
            close = true;
        }
        if close {
            self.links.deleting = None;
        }
    }
}
