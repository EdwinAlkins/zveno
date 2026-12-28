//! E04 · Dicter dans la note : un bouton micro et Ctrl+D. Chaque phrase arrive au curseur, et
//! Ctrl+Z la retire. Indisponible pendant l'enregistrement d'une réunion.
use std::time::{Duration, Instant};

use carnet_core::capture::Phase;
use carnet_core::{NoteId, t};
use eframe::egui;

use super::{Carnet, editor_id, icons, settings::SettingsTab, theme};
use crate::capture::dictation::Dictation;

#[derive(Default)]
pub(super) struct State {
    active: Option<Active>,
    /// Dernier échec, jusqu'à la phrase ou la dictée suivante.
    error: Option<&'static str>,
}

struct Active {
    note: NoteId,
    dictation: Dictation,
}

/// Place une phrase dans le texte, espaces compris. Rend le texte et la position du curseur,
/// en caractères.
fn insert(text: &str, at: usize, phrase: &str) -> (String, usize) {
    let byte = text
        .char_indices()
        .nth(at)
        .map_or(text.len(), |(byte, _)| byte);
    let (before, after) = text.split_at(byte);
    let mut out = before.to_owned();
    if before.chars().last().is_some_and(|c| !c.is_whitespace()) {
        out.push(' ');
    }
    out.push_str(phrase.trim());
    let caret = out.chars().count();
    if after.chars().next().is_some_and(char::is_alphanumeric) {
        out.push(' ');
    }
    out.push_str(after);
    (out, caret)
}

impl Carnet {
    /// Commence ou termine la dictée dans la note ouverte.
    pub fn toggle_dictation(&mut self) {
        if let Some(active) = &self.dictation.active {
            active.dictation.stop();
            return;
        }
        let Some(note) = self.open_note().cloned() else {
            return;
        };
        if self.browsing() || self.devices.visible || !self.dictation_allowed() {
            return;
        }
        let Some(config) = self.transcription.config.clone() else {
            // Le modèle s'installe dans cette rubrique.
            self.settings();
            self.set_settings_tab(SettingsTab::Audio);
            return;
        };
        self.dictate(note, Dictation::start(config));
    }

    fn dictate(&mut self, note: NoteId, dictation: Dictation) {
        self.dictation = State {
            active: Some(Active { note, dictation }),
            error: None,
        };
        self.show_preview = false;
        self.focus = true;
    }

    /// Le micro servirait deux fois, et la dictée finirait dans le verbatim.
    fn dictation_allowed(&self) -> bool {
        !self.capture_prompt
            && self.starting.is_none()
            && !self.devices.busy()
            && self.recorder.status().phase == Phase::Idle
    }

    pub fn dictating(&self) -> bool {
        self.dictation.active.is_some()
    }

    pub(super) fn stop_dictation(&mut self) {
        if let Some(active) = &self.dictation.active {
            active.dictation.stop();
        }
    }

    /// Reçoit les phrases sans attendre. Quitter la note ou son éditeur ferme le micro.
    pub(super) fn dictation_tick(&mut self, now: Instant) {
        let Some(mut active) = self.dictation.active.take() else {
            return;
        };
        if self.open_note() != Some(&active.note)
            || self.browsing()
            || self.show_preview
            || self.devices.visible
            || !self.dictation_allowed()
        {
            active.dictation.stop();
        }
        // Lue avant les phrases : aucune ne peut arriver après cette fin.
        let end = active.dictation.finished();
        while let Some(phrase) = active.dictation.next() {
            match phrase {
                Ok(text) => {
                    self.dictation.error = None;
                    self.write_phrase(&active.note, &text, now);
                }
                Err(reason) => self.dictation.error = Some(reason),
            }
        }
        match end {
            Some(result) => self.dictation.error = result.err().or(self.dictation.error),
            None => self.dictation.active = Some(active),
        }
    }

    fn write_phrase(&mut self, note: &NoteId, phrase: &str, now: Instant) {
        if self.open_note() != Some(note) {
            // Note quittée pendant la dernière phrase : elle va à la fin, sans être perdue.
            if let Some(editor) = self.others.get_mut(note) {
                let text = editor.draft.text();
                let (text, _) = insert(text, text.chars().count(), phrase);
                editor.edit(text, now);
            }
            return;
        }
        let before = self.text().unwrap_or_default().to_owned();
        let end = before.chars().count();
        let Some(ctx) = self.repaint.clone() else {
            let (text, _) = insert(&before, end, phrase);
            return self.edit(text, now);
        };
        let mut state = egui::TextEdit::load_state(&ctx, editor_id()).unwrap_or_default();
        let range = state
            .cursor
            .char_range()
            .unwrap_or_else(|| egui::text::CCursorRange::one(egui::text::CCursor::new(end)));
        // Une sélection n'est jamais remplacée : la phrase se place après.
        let at = range.primary.index.0.max(range.secondary.index.0).min(end);
        let (text, caret) = insert(&before, at, phrase);
        // Un point d'annulation par phrase.
        let mut undoer = state.undoer();
        undoer.add_undo(&(range, before));
        state.set_undoer(undoer);
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(caret),
            )));
        state.store(&ctx, editor_id());
        self.edit(text, now);
    }

    /// Largeur supplémentaire de la barre d'outils.
    pub(super) fn dictation_width(&self) -> f32 {
        if self.dictating() { 130. } else { 34. }
    }

    pub(super) fn dictation_button(&mut self, ui: &mut egui::Ui, roomy: bool) {
        let p = theme::palette(ui.ctx());
        let (label, hearing) = match &self.dictation.active {
            None => ("", false),
            Some(a) if a.dictation.stopping() => (t!("Dernière phrase…", "Last sentence…"), false),
            Some(a) if a.dictation.listening() => {
                (t!("Je vous écoute", "Listening"), a.dictation.hearing())
            }
            Some(_) => (t!("Ouverture…", "Opening…"), false),
        };
        let active = self.dictating();
        let enabled = active || self.dictation_allowed();
        let hint = if active {
            t!("Terminer la dictée · Ctrl+D", "Stop dictating · Ctrl+D")
        } else {
            t!(
                "Dicter dans la note · Ctrl+D",
                "Dictate into the note · Ctrl+D"
            )
        };
        let clicked = ui
            .add_enabled_ui(enabled, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(30., 28.), egui::Sense::click());
                let fill = if active {
                    p.accent_soft
                } else if response.hovered() {
                    p.rule
                } else {
                    egui::Color32::TRANSPARENT
                };
                ui.painter().circle_filled(rect.center(), 14., fill);
                let ink = match (enabled, hearing) {
                    (false, _) => p.muted.gamma_multiply(0.5),
                    (_, true) => p.signal,
                    _ => p.ink,
                };
                icons::draw(ui.painter(), icons::Icon::Mic, rect.center(), 17., ink);
                response.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, enabled, active, hint)
                });
                response
                    .on_hover_text(hint)
                    .on_disabled_hover_text(t!(
                        "La dictée est indisponible pendant un enregistrement.",
                        "Dictation is not available during a recording."
                    ))
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            })
            .inner;
        if roomy && active {
            theme::muted(ui, label, theme::SMALL);
        }
        if clicked {
            self.toggle_dictation();
        }
        if self.dictating() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
    }

    pub(super) fn dictation_error(&self, ui: &mut egui::Ui) {
        if let Some(error) = self.dictation.error {
            ui.vertical_centered(|ui| {
                ui.colored_label(theme::palette(ui.ctx()).signal, error);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::Store;

    #[test]
    fn espaces_autour_d_une_phrase() {
        for (text, at, expected, caret) in [
            ("", 0, "Été.", 4),
            ("Été", 3, "Été Été.", 8),
            ("a\nb", 2, "a\nÉté. b", 6),
            ("fin , suite", 4, "fin Été., suite", 8),
            ("a", 99, "a Été.", 6),
        ] {
            assert_eq!(insert(text, at, " Été. "), (expected.to_owned(), caret));
        }
    }

    fn draw(ui: &mut Carnet, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui_| ui.frame(ui_))
            .drop_without_applying_deltas();
    }

    /// Dessine jusqu'à la condition, le temps que le thread de dictée livre.
    fn until(ui: &mut Carnet, ctx: &egui::Context, done: impl Fn(&Carnet) -> bool) {
        let start = Instant::now();
        while !done(ui) {
            assert!(start.elapsed().as_secs() < 5, "{:?}", ui.text());
            draw(ui, ctx, vec![]);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn undo() -> egui::Event {
        egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }
    }

    fn notebook() -> (Carnet, egui::Context) {
        let dir = crate::testing::temp_dir("dictee");
        let (store, book) = Store::open(&dir).unwrap();
        let mut ui = Carnet::new(store, book, || {});
        ui.new_note();
        let ctx = egui::Context::default();
        draw(&mut ui, &ctx, vec![]);
        draw(&mut ui, &ctx, vec![]);
        (ui, ctx)
    }

    #[test]
    fn phrases_au_curseur_melees_a_la_frappe_et_annulables() {
        let (mut ui, ctx) = notebook();
        let note = ui.open_note().unwrap().clone();
        draw(&mut ui, &ctx, vec![egui::Event::Text("Début.".into())]);
        assert_eq!(ui.text(), Some("Début."));
        let (dictation, phrases) = Dictation::simulated();
        ui.show_preview = true;
        ui.dictate(note, dictation);
        phrases.send(Ok("Une phrase.".into())).unwrap();
        until(&mut ui, &ctx, |c| c.text() == Some("Début. Une phrase."));
        // La frappe continue juste après la phrase.
        draw(&mut ui, &ctx, vec![egui::Event::Text(" Tapé.".into())]);
        assert_eq!(ui.text(), Some("Début. Une phrase. Tapé."));
        phrases.send(Err("panne")).unwrap();
        until(&mut ui, &ctx, |c| c.dictation.error == Some("panne"));
        phrases.send(Ok("Encore.".into())).unwrap();
        until(&mut ui, &ctx, |c| c.text().unwrap().ends_with("Encore."));
        assert_eq!(ui.dictation.error, None);
        draw(&mut ui, &ctx, vec![undo()]);
        assert_eq!(ui.text(), Some("Début. Une phrase. Tapé."));
        drop(phrases);
        until(&mut ui, &ctx, |c| !c.dictating());
    }

    #[test]
    fn note_quittee_micro_ferme_et_derniere_phrase_gardee() {
        let (mut ui, ctx) = notebook();
        let first = ui.open_note().unwrap().clone();
        ui.edit("Première".into(), Instant::now());
        let (dictation, phrases) = Dictation::simulated();
        ui.dictate(first.clone(), dictation);
        draw(&mut ui, &ctx, vec![]);
        ui.new_note();
        assert_ne!(ui.open_note(), Some(&first));
        draw(&mut ui, &ctx, vec![]);
        assert!(ui.dictation.active.as_ref().unwrap().dictation.stopping());
        phrases.send(Ok("Dernière.".into())).unwrap();
        drop(phrases);
        until(&mut ui, &ctx, |c| !c.dictating());
        assert_eq!(ui.text(), Some(""));
        let (_, book) = ui.shutdown().unwrap();
        let saved = book.current(&first).unwrap().content().text();
        assert_eq!(saved, "Première Dernière.");
    }

    #[test]
    fn fermer_l_application_attend_la_derniere_phrase() {
        let (mut ui, ctx) = notebook();
        let note = ui.open_note().unwrap().clone();
        let (dictation, phrases) = Dictation::simulated();
        ui.dictate(note.clone(), dictation);
        draw(&mut ui, &ctx, vec![]);
        assert!(!ui.close_requested());
        phrases.send(Ok("Juste à temps.".into())).unwrap();
        drop(phrases);
        let (_, book) = ui.shutdown().unwrap();
        let saved = book.current(&note).unwrap().content().text();
        assert_eq!(saved, "Juste à temps.");
    }

    #[test]
    fn dictee_refusee_pendant_un_enregistrement() {
        let (mut ui, _) = notebook();
        ui.capture_prompt = true;
        ui.toggle_dictation();
        assert!(!ui.dictating());
    }
}
