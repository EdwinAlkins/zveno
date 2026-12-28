//! E03 · Confirmer les actions : repères cliquables dans l'aperçu, puis une fiche par action avec
//! le passage du verbatim, des noms et des dates à choisir. Rien n'est attribué sans validation.
use std::time::Instant;

use carnet_core::actions::{self, Action};
use carnet_core::{NoteId, Segment, SegmentId, t, tf};
use eframe::egui::{self, RichText};

use super::{Carnet, Request, clock, now_ms, theme, verbatim};
use crate::storage::ActionSource;

const MAX_NAMES: usize = 6;
const MAX_PASSAGES: usize = 3;

/// Geste sur une action de l'aperçu.
pub enum Event {
    Check(Box<Action>),
    Toggle(Box<Action>),
}

#[derive(Default)]
pub(super) struct State {
    /// Dernière note analysée : relue seulement quand son texte change.
    parsed: Option<(NoteId, String, Vec<Action>)>,
    card: Option<Card>,
    sources: Option<(NoteId, Vec<ActionSource>)>,
    undo: Option<Undo>,
}

/// Retrait annulable tant que la note n'a pas changé depuis.
struct Undo {
    note: NoteId,
    before: String,
    after: String,
}

struct Card {
    note: NoteId,
    action: Action,
    text: String,
    owner: String,
    due: Option<i64>,
    /// Saisie libre de la date, prioritaire tant qu'elle n'est pas vide.
    typed: String,
    /// Rang et total quand la fiche enchaîne plusieurs actions.
    queue: Option<(usize, usize)>,
    /// Le champ de la personne prend le focus à l'ouverture.
    focus: bool,
    error: bool,
}

impl Card {
    fn new(note: NoteId, action: Action, queue: Option<(usize, usize)>) -> Self {
        Self {
            note,
            text: action.text.clone(),
            owner: action
                .owner
                .as_ref()
                .map(|f| f.value.clone())
                .unwrap_or_default(),
            due: action.due.as_ref().map(|f| f.value),
            action,
            typed: String::new(),
            queue,
            focus: true,
            error: false,
        }
    }

    /// Échéance choisie, `Err` si la saisie n'est pas une date.
    fn chosen_due(&self, today: i64) -> Result<Option<i64>, ()> {
        if self.typed.trim().is_empty() {
            return Ok(self.due);
        }
        actions::dates(&self.typed)
            .into_iter()
            .find_map(|w| w.day(today))
            .map(Some)
            .ok_or(())
    }
}

/// Réponse à une fiche.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Confirm,
    NotAnAction,
    Skip,
}

fn local_today() -> i64 {
    let now = now_ms();
    day_of(now, clock::local_offset_minutes(now))
}

fn day_of(utc_ms: i64, offset_minutes: i16) -> i64 {
    (utc_ms + i64::from(offset_minutes) * 60_000).div_euclid(86_400_000)
}

/// « ven. 19 décembre », avec l'année si ce n'est pas celle en cours.
fn friendly(day: i64, today: i64) -> String {
    let (y, m, d) = carnet_core::export::civil(day);
    let name = clock::short_day(actions::weekday(day) as usize);
    let month = clock::month(m as usize);
    let year = if y == carnet_core::export::civil(today).0 {
        String::new()
    } else {
        format!(" {y}")
    };
    format!("{name} {d} {month}{year}")
}

/// Pastille d'un champ : pleine quand il attend une réponse, discrète une fois confirmé.
fn pill(ui: &mut egui::Ui, text: String, pending: bool) -> bool {
    let p = theme::palette(ui.ctx());
    let text = RichText::new(text)
        .size(theme::SECONDARY)
        .color(if pending { p.ink } else { p.muted });
    ui.add(
        egui::Button::new(text)
            .fill(if pending {
                p.accent_soft
            } else {
                egui::Color32::TRANSPARENT
            })
            .stroke(egui::Stroke::new(
                1.,
                if pending { p.accent } else { p.rule },
            ))
            .corner_radius(11.)
            .min_size(egui::vec2(0., 22.)),
    )
    .on_hover_text(if pending {
        t!("Vérifier cette action", "Check this action")
    } else {
        t!("Modifier cette action", "Edit this action")
    })
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

/// Une action dans l'aperçu : sa case, son texte, puis ses champs utiles.
pub(super) fn row(
    ui: &mut egui::Ui,
    action: &Action,
    text: egui::text::LayoutJob,
) -> Option<Event> {
    let mut event = None;
    let today = local_today();
    ui.push_id(action.range.start, |ui| {
        ui.horizontal_top(|ui| {
            ui.add_space(2.);
            let mut done = action.done;
            // Le nom de la case suit le texte, pour la lecture d'écran.
            let check = theme::checkbox(ui, true, &mut done, "");
            check.widget_info(|| {
                egui::WidgetInfo::selected(egui::Role::CheckBox, true, action.done, &action.text)
            });
            if check.changed() {
                event = Some(Event::Toggle(Box::new(action.clone())));
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(text);
                let mut clicked = false;
                let mark = |confirmed: bool| if confirmed { "" } else { t!(" ?", "?") };
                if action.unassigned {
                    clicked |= pill(ui, t!("Qui ?", "Who?").into(), !action.done);
                } else if let Some(owner) = &action.owner {
                    clicked |= pill(
                        ui,
                        format!("{}{}", owner.value, mark(owner.confirmed)),
                        !owner.confirmed && !action.done,
                    );
                }
                if let Some(due) = &action.due {
                    clicked |= pill(
                        ui,
                        format!("{}{}", friendly(due.value, today), mark(due.confirmed)),
                        !due.confirmed && !action.done,
                    );
                }
                if clicked {
                    event = Some(Event::Check(Box::new(action.clone())));
                }
            });
        });
    });
    event
}

/// Passages de la ligne d'origine. Le texte a pu être retouché : à défaut d'égalité, la ligne
/// qui partage au moins la moitié de ses mots.
fn passages<'a>(sources: &'a [ActionSource], text: &str) -> &'a [Segment] {
    let words = |s: &str| -> std::collections::BTreeSet<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() > 2)
            .map(str::to_owned)
            .collect()
    };
    if let Some(exact) = sources.iter().find(|s| s.label == text) {
        return &exact.passages;
    }
    let wanted = words(text);
    sources
        .iter()
        .filter_map(|s| {
            let found = words(&s.label);
            let common = wanted.intersection(&found).count();
            let all = wanted.union(&found).count();
            (common * 2 >= all && common > 0).then_some((common * 1000 / all, s))
        })
        .max_by_key(|(score, _)| *score)
        .map_or(&[], |(_, s)| &s.passages)
}

impl Carnet {
    /// Actions de la note ouverte.
    pub fn note_actions(&mut self) -> Vec<Action> {
        let Some((id, text)) = self.open.as_ref().map(|o| (&o.id, o.draft.text())) else {
            return Vec::new();
        };
        if let Some((note, known, actions)) = &self.actions.parsed
            && note == id
            && known == text
        {
            return actions.clone();
        }
        let day = self
            .entries
            .iter()
            .find(|e| &e.id == id)
            .map_or(0, |e| day_of(e.utc_ms, e.offset_minutes));
        let found = actions::parse(text, day);
        self.actions.parsed = Some((id.clone(), text.to_owned(), found.clone()));
        found
    }

    /// Sous le titre : combien d'actions attendent, et l'annulation du dernier retrait.
    pub(super) fn actions_chip(&mut self, ui: &mut egui::Ui) {
        let count = self.note_actions().iter().filter(|a| a.pending()).count();
        if count > 0 {
            let label = match count {
                1 => t!("Vérifier 1 action", "Check 1 action").to_owned(),
                n => tf!("Vérifier {n} actions", "Check {n} actions"),
            };
            if pill(ui, label, true) {
                self.check_actions();
            }
        }
        self.undo_link(ui);
    }

    fn undo_link(&mut self, ui: &mut egui::Ui) {
        let open = self
            .open
            .as_ref()
            .map(|o| (o.id.clone(), o.draft.text().to_owned()));
        self.actions.undo = self
            .actions
            .undo
            .take()
            .filter(|u| open.is_some_and(|(id, text)| u.note == id && u.after == text));
        if self.actions.undo.is_none() {
            return;
        }
        theme::muted(ui, t!("Action retirée", "Action removed"), theme::SECONDARY);
        if ui.link(t!("Annuler", "Undo")).clicked() {
            self.undo_removal();
        }
    }

    pub fn undo_removal(&mut self) {
        if let Some(undo) = self.actions.undo.take()
            && self.open_note() == Some(&undo.note)
            && self.text() == Some(undo.after.as_str())
        {
            self.edit(undo.before, Instant::now());
        }
    }

    /// Enchaîne les actions à confirmer, dans l'ordre de la note.
    pub fn check_actions(&mut self) {
        let pending: Vec<_> = self
            .note_actions()
            .into_iter()
            .filter(Action::pending)
            .collect();
        let total = pending.len();
        if let Some(first) = pending.into_iter().next() {
            self.open_card(first, Some((1, total)));
        }
    }

    pub(super) fn action_event(&mut self, event: Event, now: Instant) {
        match event {
            Event::Check(action) => self.open_card(*action, None),
            Event::Toggle(action) => {
                // Seule la case change : une proposition en attente le reste.
                let line = if let Some(rest) = action.raw.strip_prefix("- [ ] ") {
                    format!("- [x] {rest}")
                } else if action.done {
                    format!("- [ ] {}", action.raw.get(6..).unwrap_or_default())
                } else {
                    // Ancien compte rendu, sans case.
                    actions::confirmed(&action.text, "", None, true)
                };
                if let Some(text) = self.text().and_then(|t| action.replace(t, Some(&line))) {
                    self.edit(text, now);
                }
            }
        }
    }

    fn open_card(&mut self, action: Action, queue: Option<(usize, usize)>) {
        let Some(note) = self.open_note().cloned() else {
            return;
        };
        // Relu à chaque ouverture : le verbatim a pu être corrigé ou purgé.
        if self.actions.card.is_none() {
            self.actions.sources = None;
            if let Err(e) = self.send(Request::ActionSources(note.clone())) {
                self.errors.push(e);
            }
        }
        self.actions.card = Some(Card::new(note, action, queue));
    }

    pub(super) fn action_sources_received(
        &mut self,
        note: NoteId,
        result: Result<Vec<ActionSource>, String>,
    ) {
        match result {
            Ok(sources) => self.actions.sources = Some((note, sources)),
            Err(e) => {
                self.actions.sources = Some((note, Vec::new()));
                self.errors.push(e);
            }
        }
    }

    /// Applique la réponse à la fiche ouverte, puis passe à la suivante.
    pub fn answer_action(&mut self, answer: Answer) {
        let Some(mut card) = self.actions.card.take() else {
            return;
        };
        let before = self.text().unwrap_or_default().to_owned();
        // Position à partir de laquelle chercher la suivante.
        let mut after = card.action.range.end;
        if answer != Answer::Skip {
            let line = match (answer, card.chosen_due(local_today())) {
                (Answer::NotAnAction, _) => None,
                (_, Ok(due)) if !card.text.trim().is_empty() => Some(actions::confirmed(
                    &card.text,
                    &card.owner,
                    due,
                    card.action.done,
                )),
                _ => {
                    self.actions.card = Some(card);
                    return;
                }
            };
            let Some(text) = card.action.replace(&before, line.as_deref()) else {
                card.error = true;
                self.actions.card = Some(card);
                return;
            };
            after = card.action.range.start + line.as_ref().map_or(0, String::len);
            if line.is_none() {
                self.actions.undo = Some(Undo {
                    note: card.note.clone(),
                    before,
                    after: text.clone(),
                });
            }
            self.edit(text, Instant::now());
        }
        let Some((rank, total)) = card.queue else {
            return;
        };
        let next = self
            .note_actions()
            .into_iter()
            .find(|a| a.pending() && a.range.start >= after);
        if let Some(next) = next {
            // `card` reste ouverte entre deux actions : les sources sont déjà lues.
            self.actions.card = Some(Card::new(card.note, next, Some((rank + 1, total))));
        }
    }

    /// Personne et échéance de la fiche ouverte, pour les essais.
    pub fn fill_action(&mut self, owner: &str, due: &str) {
        if let Some(card) = &mut self.actions.card {
            card.owner = owner.into();
            card.typed = due.into();
        }
    }

    /// Texte de l'action dont la fiche est ouverte.
    pub fn action_checked(&self) -> Option<&str> {
        self.actions.card.as_ref().map(|c| c.action.text.as_str())
    }

    /// Noms proposés : celui de l'action, ceux du passage, « Moi », puis ceux déjà confirmés.
    fn candidates(&mut self, action: &Action, heard: &[Segment]) -> Vec<String> {
        let mut names: Vec<String> = action.owner.iter().map(|f| f.value.clone()).collect();
        names.extend(actions::names(&action.text));
        names.extend(heard.iter().flat_map(|s| actions::names(&s.text)));
        names.truncate(MAX_NAMES - 1);
        names.push(t!("Moi", "Me").into());
        names.extend(
            self.note_actions()
                .into_iter()
                .filter_map(|a| a.owner.filter(|f| f.confirmed))
                .map(|f| f.value),
        );
        let mut seen = std::collections::BTreeSet::new();
        names.retain(|n| seen.insert(n.to_lowercase()));
        names.truncate(MAX_NAMES);
        names
    }

    pub(super) fn action_card(&mut self, ctx: &egui::Context) {
        if self
            .actions
            .card
            .as_ref()
            .is_some_and(|c| self.open_note() != Some(&c.note))
        {
            self.actions.card = None;
        }
        let Some(mut card) = self.actions.card.take() else {
            return;
        };
        let loaded = self
            .actions
            .sources
            .as_ref()
            .filter(|(note, _)| note == &card.note);
        let heard: Option<Vec<Segment>> =
            loaded.map(|(_, sources)| passages(sources, &card.action.text).to_vec());
        let names = self.candidates(&card.action, heard.as_deref().unwrap_or_default());
        let today = local_today();
        let p = theme::palette(ctx);
        let mut answer = None;
        let mut jump: Option<SegmentId> = None;
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("fiche-action"))
            .frame(
                egui::Frame::new()
                    .fill(p.paper)
                    .stroke(egui::Stroke::new(1., p.rule))
                    .corner_radius(14)
                    .inner_margin(egui::Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(ui.ctx().content_rect().width().clamp(320., 560.) - 40.);
                ui.horizontal(|ui| {
                    let title = match card.queue {
                        Some((rank, total)) if total > 1 => {
                            tf!("Action {rank} sur {total}", "Action {rank} of {total}")
                        }
                        _ => "Action".to_owned(),
                    };
                    ui.label(RichText::new(title).font(theme::title(ui, 22.)));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        close = ui.small_button(t!("Fermer", "Close")).clicked();
                    });
                });
                ui.add_space(8.);
                let mut enter = false;
                let mut submitted = |r: &egui::Response| {
                    enter |= r.lost_focus() && r.ctx.input(|i| i.key_pressed(egui::Key::Enter));
                };
                ui.add(
                    egui::TextEdit::multiline(&mut card.text)
                        .return_key(None)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                match heard.as_deref() {
                    None => {
                        theme::muted(ui, t!("Chargement…", "Loading…"), theme::SECONDARY);
                    }
                    Some([]) => {}
                    Some(heard) => {
                        ui.add_space(4.);
                        egui::ScrollArea::vertical()
                            .id_salt("passages-action")
                            .max_height(130.)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for s in heard.iter().take(MAX_PASSAGES) {
                                    ui.push_id(s.id.as_str(), |ui| {
                                        let place = format!(
                                            "{} · {}",
                                            verbatim::time(s.start_ms),
                                            verbatim::speaker(s.track)
                                        );
                                        if ui
                                            .link(RichText::new(place).size(theme::SMALL))
                                            .on_hover_text(t!(
                                                "Ouvrir ce passage du verbatim",
                                                "Open this transcript passage"
                                            ))
                                            .clicked()
                                        {
                                            jump = Some(s.id.clone());
                                        }
                                        theme::muted(
                                            ui,
                                            tf!("« {} »", "“{}”", s.text.trim()),
                                            theme::SECONDARY,
                                        );
                                    });
                                }
                            });
                    }
                }
                ui.add_space(12.);
                ui.strong(t!("Responsable", "Owner"));
                ui.horizontal_wrapped(|ui| {
                    for name in &names {
                        if ui.selectable_label(card.owner == *name, name).clicked() {
                            // Un second clic retire le choix.
                            card.owner = if card.owner == *name {
                                String::new()
                            } else {
                                name.clone()
                            };
                        }
                    }
                    let field = ui.add(
                        egui::TextEdit::singleline(&mut card.owner)
                            .hint_text(t!("Personne", "Nobody"))
                            .desired_width(150.),
                    );
                    if card.focus {
                        field.request_focus();
                        card.focus = false;
                    }
                    submitted(&field);
                });
                ui.add_space(10.);
                ui.strong(t!("Échéance", "Due"));
                ui.horizontal_wrapped(|ui| {
                    let next = |weekday| actions::When::Weekday(weekday).day(today);
                    let mut days: Vec<i64> = card.action.due.iter().map(|f| f.value).collect();
                    days.extend(
                        [Some(today), Some(today + 1), next(4), next(0)]
                            .into_iter()
                            .flatten(),
                    );
                    let mut seen = std::collections::BTreeSet::new();
                    days.retain(|d| seen.insert(*d));
                    let free = card.typed.trim().is_empty();
                    if ui
                        .selectable_label(free && card.due.is_none(), t!("Aucune", "None"))
                        .clicked()
                    {
                        card.due = None;
                        card.typed.clear();
                    }
                    for day in days {
                        let label = if day == today {
                            t!("Aujourd'hui", "Today").to_owned()
                        } else {
                            friendly(day, today)
                        };
                        if ui
                            .selectable_label(free && card.due == Some(day), label)
                            .clicked()
                        {
                            card.due = Some(day);
                            card.typed.clear();
                        }
                    }
                    submitted(
                        &ui.add(
                            egui::TextEdit::singleline(&mut card.typed)
                                .hint_text(t!("Autre : 15/01", "Other: 15 January"))
                                .desired_width(130.),
                        ),
                    );
                });
                let due = card.chosen_due(today);
                match due {
                    Err(()) => {
                        ui.colored_label(
                            p.signal,
                            t!("Date non reconnue.", "Date not recognized."),
                        );
                    }
                    Ok(Some(day)) if !card.typed.trim().is_empty() => {
                        theme::muted(ui, friendly(day, today), theme::SECONDARY);
                    }
                    Ok(_) => {}
                }
                if card.error {
                    ui.colored_label(
                        p.signal,
                        t!(
                            "Cette action a changé dans la note. Fermez la fiche et réessayez.",
                            "This action has changed in the note. Close this and try again."
                        ),
                    );
                }
                ui.add_space(14.);
                ui.horizontal(|ui| {
                    let ready = due.is_ok() && !card.text.trim().is_empty();
                    let confirm = ui
                        .add_enabled(ready, theme::primary(ui, t!("Confirmer", "Confirm")))
                        .on_hover_text(t!("Entrée", "Enter"));
                    if confirm.clicked() || (enter && ready) {
                        answer = Some(Answer::Confirm);
                    }
                    if ui
                        .add(theme::secondary(ui, t!("Pas une action", "Not an action")))
                        .clicked()
                    {
                        answer = Some(Answer::NotAnAction);
                    }
                    if card.queue.is_some() && ui.button(t!("Passer", "Skip")).clicked() {
                        answer = Some(Answer::Skip);
                    }
                });
            });
        close |= modal.should_close();
        self.actions.card = Some(card);
        if let Some(segment) = jump {
            self.actions.card = None;
            self.show_transcript(Some(segment));
        } else if close {
            self.actions.card = None;
        } else if let Some(answer) = answer {
            self.answer_action(answer);
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carnet_core::{RevisionNumber, Stability, Track};

    #[test]
    fn sources_retrouvees_apres_une_retouche() {
        let source = |label: &str, id: &str| ActionSource {
            label: label.into(),
            passages: vec![Segment {
                id: SegmentId::new(id).unwrap(),
                revision: RevisionNumber::FIRST,
                track: Track::Output,
                start_ms: 0,
                stability: Stability::Final,
                text: "…".into(),
            }],
        };
        let sources = [
            source("Envoyer un message sur le split d'EPR.", "1"),
            source("Discuter avec Jason concernant le split d'EPR.", "2"),
        ];
        let id = |text: &str| passages(&sources, text).first().map(|s| s.id.as_str());
        assert_eq!(id("Envoyer un message sur le split d'EPR."), Some("1"));
        assert_eq!(
            id("Discuter avec Jason sur le split d'EPR lundi"),
            Some("2")
        );
        assert_eq!(id("Acheter du pain"), None);
    }

    #[test]
    fn date_lisible() {
        let day = actions::from_iso("2026-12-18").unwrap();
        assert_eq!(friendly(day, day), "ven. 18 décembre");
        assert_eq!(friendly(day + 14, day), "ven. 1 janvier 2027");
    }
}
