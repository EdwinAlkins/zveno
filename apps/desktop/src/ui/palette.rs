//! Barre centrale (Ctrl+Espace ou Ctrl+K) : chercher dans les notes et le verbatim, ou poser
//! une question à la réunion ouverte ou à toutes les réunions. Elle assemble des briques
//! existantes : une recherche indépendante de celle de la barre latérale, la question sur la
//! réunion (L02) et la question sur toutes les réunions (L06). Rien n'est envoyé sans Entrée.
use carnet_core::NoteId;
use carnet_core::{t, tf};
use eframe::egui;

use super::search::Search;
use super::{Carnet, theme};
use crate::storage::Hit;

/// Numéros de génération réservés aux recherches de la barre centrale.
pub(super) const GENERATION_BASE: u64 = 1 << 48;
/// Nombre de résultats montrés sous le champ.
const SHOWN: usize = 8;
/// Une question commence à quatre caractères, comme pour toutes les réunions.
const MIN_QUESTION: usize = 4;
/// Hauteur d'une ligne de résultat (titre, détail et marges).
const ROW_HEIGHT: f32 = 58.;

pub(super) struct CommandBar {
    pub open: bool,
    query: String,
    pub search: Search,
    selected: usize,
    focus: bool,
}

impl Default for CommandBar {
    fn default() -> Self {
        Self {
            open: false,
            query: String::new(),
            search: Search::starting_at(GENERATION_BASE),
            selected: 0,
            focus: false,
        }
    }
}

/// Ligne de la barre, dans l'ordre d'affichage.
#[derive(Clone, Debug, PartialEq)]
enum Entry {
    AskMeeting,
    AskAll,
    Note(String),
    Passage { session: String, segment: String },
}

/// « … ? » ou un mot interrogatif en tête : la saisie est une question.
fn looks_like_question(query: &str) -> bool {
    const WORDS: &[&str] = &[
        "qui", "quoi", "que", "qu'", "qu’", "quel", "quelle", "quels", "quelles", "quand",
        "comment", "pourquoi", "où", "combien", "what", "who", "when", "where", "why", "how",
        "which", "did", "does", "is", "are", "can", "should",
    ];
    let lower = query.to_lowercase();
    lower.ends_with('?')
        || lower.starts_with("est-ce")
        || WORDS.iter().any(|w| {
            lower.starts_with(w)
                && (w.ends_with(['\'', '’'])
                    || lower[w.len()..].starts_with(|c: char| !c.is_alphanumeric()))
        })
}

impl Carnet {
    /// Ouvre la barre centrale, vide et prête à la saisie.
    pub fn open_command_bar(&mut self) {
        let bar = &mut self.command_bar;
        bar.open = true;
        bar.focus = true;
        bar.selected = 0;
        bar.query.clear();
        bar.search.set_input("");
    }

    pub(super) fn command_bar_open(&self) -> bool {
        self.command_bar.open
    }

    /// Saisie dans la barre (essais et captures).
    pub(super) fn type_in_command_bar(&mut self, text: &str) {
        self.command_bar.query = text.to_owned();
        self.command_bar.search.set_input(text);
        self.command_bar.selected = 0;
    }

    /// Notes et passages trouvés, et les questions possibles : en tête si la saisie
    /// ressemble à une question, après les résultats sinon.
    fn bar_entries(&self, hits: &[Hit]) -> Vec<(Entry, String, String)> {
        let query = self.command_bar.query.trim();
        let mut out = Vec::new();
        let mut found = Vec::new();
        if query.chars().count() >= MIN_QUESTION {
            let title = self
                .open_note()
                .and_then(|id| self.entries.iter().find(|e| &e.id == id))
                .map(|e| e.title.clone());
            if self.current_session().is_some() && self.assistant_available() {
                out.push((
                    Entry::AskMeeting,
                    tf!(
                        "Demander à cette réunion : {query}",
                        "Ask this meeting: {query}"
                    ),
                    title.unwrap_or_else(|| t!("Note ouverte", "Open note").into()),
                ));
            }
            if self.local.is_some() {
                out.push((
                    Entry::AskAll,
                    tf!(
                        "Demander à toutes les réunions : {query}",
                        "Ask all meetings: {query}"
                    ),
                    t!(
                        "Verbatim de toutes les séances, jamais vos notes · sur cet ordinateur",
                        "Transcripts of every session, never your notes · on this computer"
                    )
                    .into(),
                ));
            }
        }
        for hit in hits.iter().take(SHOWN) {
            let snippet = hit.snippet.replace(['[', ']'], "");
            if hit.segment_text.is_some() {
                let who = match hit.track.as_deref() {
                    Some("micro") => t!("Moi", "Me"),
                    _ => "Participants",
                };
                let title = self
                    .entries
                    .iter()
                    .find(|e| e.session.as_str() == hit.session)
                    .map_or(t!("Séance", "Session"), |e| e.title.as_str());
                found.push((
                    Entry::Passage {
                        session: hit.session.clone(),
                        segment: hit.reference.clone(),
                    },
                    snippet,
                    tf!("Verbatim · {who} · {title}", "Transcript · {who} · {title}"),
                ));
            } else {
                let mut detail = String::from("Note");
                if !hit.project.is_empty() {
                    detail.push_str(&format!(" · {}", hit.project));
                }
                found.push((
                    Entry::Note(hit.reference.clone()),
                    if hit.title.is_empty() {
                        t!("Sans titre", "Untitled").into()
                    } else {
                        hit.title.clone()
                    },
                    format!("{detail} · {snippet}"),
                ));
            }
        }
        if looks_like_question(query) {
            out.extend(found);
        } else {
            found.extend(out);
            out = found;
        }
        out
    }

    pub(super) fn command_bar(&mut self, ctx: &egui::Context) {
        if !self.command_bar.open {
            return;
        }
        let p = theme::palette(ctx);
        let hits = match self.command_bar.search.hits() {
            Some(Ok(hits)) => hits.clone(),
            _ => Vec::new(),
        };
        let entries = self.bar_entries(&hits);
        let searching =
            !self.command_bar.query.trim().is_empty() && self.command_bar.search.hits().is_none();
        let error = match self.command_bar.search.hits() {
            Some(Err(e)) => Some(e.clone()),
            _ => None,
        };
        // Clavier : flèches pour choisir, Entrée pour valider, Échap pour fermer.
        let (down, up, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            )
        });
        let bar = &mut self.command_bar;
        if !entries.is_empty() {
            if down {
                bar.selected = (bar.selected + 1).min(entries.len() - 1);
            }
            if up {
                bar.selected = bar.selected.saturating_sub(1);
            }
        }
        bar.selected = bar.selected.min(entries.len().saturating_sub(1));
        let mut chosen = enter.then(|| entries.get(bar.selected).cloned()).flatten();
        let width = ctx.content_rect().width().clamp(340., 640.) - 40.;
        let id = egui::Id::unique("carnet-barre-centrale");
        let modal = egui::Modal::new(id)
            .area(
                egui::Modal::default_area(id)
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0., 110.)),
            )
            .frame(
                egui::Frame::new()
                    .fill(p.paper)
                    .stroke(egui::Stroke::new(1., p.rule))
                    .corner_radius(16)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ctx, |ui| {
                ui.set_width(width);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut bar.query)
                        .id(egui::Id::unique("carnet-barre-centrale-champ"))
                        .hint_text(t!("Rechercher dans les notes ou poser une question…", "Search notes or ask a question…"))
                        .font(egui::FontId::proportional(20.))
                        .frame(egui::Frame::NONE)
                        .desired_width(f32::INFINITY),
                );
                if std::mem::take(&mut bar.focus) {
                    field.request_focus();
                }
                if field.changed() {
                    bar.search.set_input(&bar.query);
                    bar.selected = 0;
                }
                if bar.query.trim().is_empty() {
                    ui.add_space(6.);
                    ui.label(
                        egui::RichText::new(
                            t!("Tapez quelques mots. Entrée ouvre le résultat choisi ou pose la question.", "Type a few words. Enter opens the selected result or asks the question."),
                        )
                        .size(super::theme::SECONDARY)
                        .color(p.muted),
                    );
                    return;
                }
                ui.add_space(6.);
                ui.separator();
                if let Some(e) = &error {
                    ui.colored_label(p.signal, e);
                }
                if entries.is_empty() {
                    ui.label(
                        egui::RichText::new(if searching {
                            t!("Recherche…", "Searching…")
                        } else {
                            t!("Aucun résultat", "No results")
                        })
                        .size(super::theme::SECONDARY)
                        .color(p.muted),
                    );
                }
                // Hauteur fixée d'après le nombre de lignes : une zone qui se rétrécit garde
                // sinon la taille de l'image précédente et coupe les résultats arrivés depuis.
                let rows = (entries.len() as f32 * ROW_HEIGHT)
                    .min(ui.ctx().content_rect().height() - 260.)
                    .max(ROW_HEIGHT);
                egui::ScrollArea::vertical()
                    .min_scrolled_height(rows)
                    .max_height(rows)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for (i, entry) in entries.iter().enumerate() {
                            let (kind, title, detail) = entry;
                            let ask = matches!(kind, Entry::AskMeeting | Entry::AskAll);
                            let selected = i == bar.selected;
                            let frame = egui::Frame::new()
                                .fill(if selected { p.accent_soft } else { p.paper })
                                .corner_radius(10)
                                .inner_margin(egui::Margin::symmetric(10, 7));
                            let response = frame
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    let mut text = egui::RichText::new(title).size(15.);
                                    if ask {
                                        text = text.color(p.accent).strong();
                                    }
                                    ui.add(egui::Label::new(text).truncate());
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(detail).size(super::theme::SMALL).color(p.muted),
                                        )
                                        .truncate(),
                                    );
                                })
                                .response
                                .interact(egui::Sense::click())
                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                            if response.hovered() {
                                bar.selected = i;
                            }
                            if response.clicked() {
                                chosen = Some(entry.clone());
                            }
                            if selected && (up || down) {
                                response.scroll_to_me(None);
                            }
                        }
                    });
            });
        if modal.should_close() {
            self.command_bar.open = false;
        }
        let Some((entry, _, _)) = chosen else {
            return;
        };
        let question = self.command_bar.query.trim().to_owned();
        self.command_bar.open = false;
        match entry {
            Entry::AskMeeting => {
                self.show_transcript(None);
                self.ask_meeting(&question);
            }
            Entry::AskAll => self.ask_corpus(question),
            Entry::Note(reference) => {
                if let Ok(id) = NoteId::new(&reference) {
                    self.open(&id);
                }
            }
            Entry::Passage { session, segment } => self.open_passage(&session, &segment),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::looks_like_question;

    #[test]
    fn questions_reconnues() {
        for q in [
            "Qu'a-t-on décidé ?",
            "quand livre-t-on",
            "Qui prépare le jeu",
            "est-ce validé",
            "budget ?",
        ] {
            assert!(looks_like_question(q), "{q}");
        }
        for q in ["sondage", "quelconque note", "budget salon", "quiz"] {
            assert!(!looks_like_question(q), "{q}");
        }
    }
}
