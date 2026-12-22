//! L06 · Questions sur toutes les réunions : recherche locale des passages de verbatim, puis
//! réponse courte du moteur local, citée avec la note et le jour de chaque source. Les blocs
//! de note ne sont jamais lus ici ; rien ne part chez un fournisseur.
use carnet_core::{t, tf};
use std::sync::mpsc::{Receiver, channel};

use super::{Carnet, Request, clock::local_day, theme};
use crate::inference::Answer;
use crate::storage::CorpusPassage;
use eframe::egui::{self, RichText};

#[derive(Default)]
pub struct Corpus {
    /// Question envoyée à la base, passages attendus.
    asked: Option<String>,
    pub(super) stop: crate::inference::Stop,
    job: Option<Receiver<Result<Answer, String>>>,
    pub shown: Option<Shown>,
}

pub struct Shown {
    pub question: String,
    pub passages: Vec<CorpusPassage>,
    /// `None` tant que le moteur calcule.
    pub answer: Option<Result<Answer, String>>,
}

impl Corpus {
    pub fn busy(&self) -> bool {
        self.asked.is_some() || self.job.is_some()
    }
}

/// Texte envoyé au moteur : la provenance d'abord, pour que la réponse puisse la nommer.
pub fn engine_text(p: &CorpusPassage) -> String {
    let title = if p.title.trim().is_empty() {
        t!("Sans titre", "Untitled")
    } else {
        p.title.trim()
    };
    format!("[{} · {}] {}", title, local_day(p.utc_ms, 0), p.text)
}

impl Carnet {
    /// Bouton sous la recherche : la saisie devient la question.
    pub(super) fn corpus_button(&mut self, ui: &mut egui::Ui, question: &str) {
        let question = question.trim();
        if question.chars().count() < 4 {
            return;
        }
        let enabled = self.local.is_some() && !self.corpus.busy();
        let button = ui.add_enabled(
            enabled,
            super::theme::secondary(ui, t!("Demander à toutes les réunions", "Ask all meetings")),
        );
        let button = if self.local.is_none() {
            button.on_disabled_hover_text(t!(
                "Moteur local non réglé (voir le README).",
                "Local engine not set up (see the README)."
            ))
        } else {
            button
        };
        if button.clicked() {
            self.ask_corpus(question.to_owned());
        }
    }

    pub fn ask_corpus(&mut self, question: String) {
        match self.send(Request::Corpus {
            question: question.clone(),
        }) {
            Ok(()) => {
                self.corpus.asked = Some(question.clone());
                self.corpus.shown = Some(Shown {
                    question,
                    passages: Vec::new(),
                    answer: None,
                });
            }
            Err(e) => self.errors.push(e),
        }
    }

    pub(super) fn corpus_received(
        &mut self,
        question: String,
        result: Result<Vec<CorpusPassage>, String>,
        stop: crate::inference::Stop,
    ) {
        if self.corpus.asked.as_deref() != Some(question.as_str()) {
            return;
        }
        self.corpus.asked = None;
        self.corpus.stop = stop.clone();
        if stop.cancelled() {
            self.corpus = Default::default();
            return;
        }
        let finish = |me: &mut Self, passages, answer| {
            me.corpus.shown = Some(Shown {
                question: question.clone(),
                passages,
                answer: Some(answer),
            });
        };
        let passages = match result {
            Ok(p) if p.is_empty() => {
                return finish(
                    self,
                    Vec::new(),
                    Err(t!(
                        "Aucun passage ne parle de cela.",
                        "No passage mentions this."
                    )
                    .into()),
                );
            }
            Ok(p) => p,
            Err(e) => return finish(self, Vec::new(), Err(e)),
        };
        let Some(local) = self.local.clone() else {
            return finish(
                self,
                passages,
                Err(t!("Moteur local non réglé.", "Local engine not set up.").into()),
            );
        };
        let local = local.scoped(stop);
        let texts: Vec<String> = passages.iter().map(engine_text).collect();
        let (send, receive) = channel();
        let q = question.clone();
        let spawned = std::thread::Builder::new()
            .name("corpus".into())
            .spawn(move || {
                let answer = local
                    .ask(&q, &texts)
                    .map_err(|e| super::catchup::failure(e, crate::inference::local_place()));
                let _ = send.send(answer);
            });
        match spawned {
            Ok(_) => {
                self.corpus.job = Some(receive);
                self.corpus.shown = Some(Shown {
                    question,
                    passages,
                    answer: None,
                });
            }
            Err(e) => finish(self, passages, Err(e.to_string())),
        }
    }

    /// Fenêtre de réponse, tant qu'elle n'est pas fermée.
    pub(super) fn corpus_window(&mut self, ctx: &egui::Context) {
        if let Some(job) = &self.corpus.job
            && let Ok(answer) = job.try_recv()
        {
            self.corpus.job = None;
            if let Some(shown) = &mut self.corpus.shown {
                shown.answer = Some(answer);
            }
        }
        if self.corpus.job.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        let Some(shown) = &self.corpus.shown else {
            return;
        };
        let p = theme::palette(ctx);
        let mut open = true;
        egui::Window::new(t!("Toutes les réunions", "All meetings"))
            .open(&mut open)
            .default_width(520.)
            .show(ctx, |ui| {
                ui.label(RichText::new(&shown.question).strong());
                ui.add_space(6.);
                match &shown.answer {
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tf!(
                                "Lecture de {} passage(s) sur cet ordinateur…",
                                "Reading {} passage(s) on this computer…",
                                shown.passages.len()
                            ));
                        });
                    }
                    Some(Err(e)) => {
                        ui.colored_label(p.signal, e);
                    }
                    Some(Ok(answer)) => {
                        ui.label(&answer.text);
                        let cited: Vec<&CorpusPassage> = answer
                            .passages
                            .iter()
                            .filter_map(|n| shown.passages.get(n.checked_sub(1)?))
                            .collect();
                        if cited.is_empty() {
                            ui.small(t!(
                                "Aucune source citée : réponse à vérifier.",
                                "No source cited: check this answer."
                            ));
                        }
                        for passage in cited {
                            ui.separator();
                            ui.small(
                                RichText::new(format!(
                                    "{} · {}",
                                    if passage.title.is_empty() {
                                        t!("Sans titre", "Untitled")
                                    } else {
                                        &passage.title
                                    },
                                    local_day(passage.utc_ms, 0)
                                ))
                                .color(p.muted),
                            );
                            ui.label(RichText::new(&passage.text).size(super::theme::SECONDARY));
                        }
                        ui.add_space(4.);
                        ui.small(
                            RichText::new(t!(
                                "Calculé sur cet ordinateur",
                                "Computed on this computer"
                            ))
                            .color(p.muted),
                        );
                    }
                }
            });
        if !open {
            self.corpus.stop.cancel();
            self.corpus = Default::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provenance_en_tete_du_passage() {
        let p = CorpusPassage {
            session: "s".into(),
            reference: "S1".into(),
            title: "".into(),
            utc_ms: 0,
            text: "On garde le plan.".into(),
        };
        assert_eq!(
            engine_text(&p),
            "[Sans titre · 1970-01-01] On garde le plan."
        );
    }
}
