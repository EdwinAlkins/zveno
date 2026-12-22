//! L01 · « Qu'ai-je manqué ? » : résumé des dernières minutes de verbatim définitif.
//! La génération tourne hors de la boucle egui ; la capture continue pendant ce temps.
use carnet_core::{t, tf};
use std::sync::mpsc::{Receiver, channel};

use super::{Carnet, Request, theme};
use crate::inference::{Answer, Assistant, CatchUp, TokenGauge, TransportError, local_place};
use carnet_core::SessionId;
use eframe::egui::{self, RichText};
use std::sync::Arc;

/// Périodes proposées, en minutes.
const PERIODS: [u32; 3] = [5, 10, 15];
/// Période demandée pour une question : toute la séance (les 250 derniers passages).
const WHOLE: u32 = u32::MAX;

/// Passages lus (début en ms, texte).
type Passages = Vec<(u64, String)>;

/// L02 · Question posée et réponse, gardées le temps de la séance, hors du texte de la note.
pub struct Asked {
    pub question: String,
    pub answer: Result<Answer, String>,
    passages: Vec<(u64, String)>,
}

#[derive(Default)]
pub struct CatchUpState {
    pub minutes: u32,
    /// Passages demandés à la base, réponse attendue.
    asked: Option<SessionId>,
    /// Génération en cours.
    job: Option<Receiver<Result<CatchUp, String>>>,
    /// Passages résumés (début en ms, texte), pour montrer les citations.
    passages: Vec<(u64, String)>,
    pub result: Option<Result<CatchUp, String>>,
    /// L02 · Question en cours de saisie, question envoyée, réponse attendue, historique.
    pub question: String,
    asking: Option<String>,
    answer_job: Option<Receiver<(Passages, Result<Answer, String>)>>,
    pub history: Vec<Asked>,
    /// Voie choisie : `true` chez le fournisseur réglé, `false` sur cet ordinateur.
    pub remote: bool,
    stop: crate::inference::Stop,
    authorized: Option<(crate::inference::RemoteConfig, Arc<TokenGauge>)>,
    /// Où le dernier résumé a été calculé.
    place: String,
    /// Question à envoyer à la prochaine image, sans clic (captures et essais).
    submit: bool,
}

impl Drop for CatchUpState {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}
impl CatchUpState {
    pub fn busy(&self) -> bool {
        self.asked.is_some() || self.job.is_some() || self.answer_job.is_some()
    }
}

fn clock(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// Message lisible d'un échec ; seule la voie locale garantit que rien n'est parti.
pub(super) fn failure(error: TransportError, place: &str) -> String {
    match error {
        TransportError::Context => t!("Contexte trop long. Réduisez la période ou la question.", "Context too long. Shorten the period or the question.").into(),
        TransportError::InvalidResponse => {
            t!("Réponse ou références invalides. Rien n’a été ajouté.", "Invalid response or references. Nothing was added.").into()
        }
        TransportError::TokenLimit { .. } => {
            t!("Limite du mois insuffisante · rien n'a été envoyé. Elle se règle dans Réglages → Assistant IA.", "Monthly limit too low · nothing was sent. Change it in Settings → AI assistant.").into()
        }
        TransportError::Offline => tf!("{place} injoignable · rien n'a été envoyé.", "{place} unreachable · nothing was sent."),
        TransportError::SecretUnavailable(_) => t!("Clé introuvable dans le trousseau.", "Key not found in the keyring.").into(),
        _ if place == local_place() => t!("Moteur local indisponible · rien n'a quitté le poste.", "Local engine unavailable · nothing left this computer.").into(),
        _ => tf!("Réponse refusée ou illisible de {place}.", "Rejected or unreadable response from {place}."),
    }
}

fn kind_label(kind: &str) -> &'static str {
    match kind {
        "decision" => t!("Décision", "Decision"),
        "action" => "Action",
        "question_ouverte" => t!("Question ouverte", "Open question"),
        _ => "Point",
    }
}

impl Carnet {
    /// Pose une question sur la réunion ouverte, comme si elle était tapée puis validée
    /// (captures et essais). Le verbatim doit être affiché.
    pub(super) fn ask_meeting(&mut self, question: &str) {
        self.catch_up.question = question.to_owned();
        self.catch_up.submit = true;
    }

    /// Rattrapage ou question en cours de calcul.
    pub(super) fn assistant_busy(&self) -> bool {
        self.catch_up.busy()
    }

    /// Voie disponible pour le rattrapage et les questions.
    pub(super) fn assistant_available(&self) -> bool {
        self.local.is_some() || self.remote_ready().is_some()
    }

    pub(super) fn discard_cancelled(&mut self) {
        if self.catch_up.stop.cancelled() {
            self.catch_up = Default::default();
            self.catch_up.result =
                Some(Err(
                    t!("Traitement interrompu.", "Processing interrupted.").into()
                ));
        }
        if self.corpus.stop.cancelled() {
            self.corpus = Default::default();
        }
    }

    fn chosen_provider(&self) -> Option<crate::inference::RemoteConfig> {
        if self.catch_up.remote || self.local.is_none() {
            self.remote_ready().map(|(s, _)| s.config)
        } else {
            None
        }
    }

    fn assistant(&mut self) -> Result<Arc<dyn Assistant + Send + Sync>, String> {
        if let Some((config, gauge)) = self.catch_up.authorized.take() {
            return super::provider::remote_assistant(config, gauge).ok_or_else(|| {
                t!(
                    "Clé introuvable dans le trousseau.",
                    "Key not found in the keyring."
                )
                .into()
            });
        }
        match &self.local {
            Some(local) => Ok(Arc::new(local.scoped(self.catch_up.stop.clone()))),
            None => Err(t!("Aucun moteur disponible.", "No engine available.").into()),
        }
    }

    /// Réponse de la base : lance la génération sur le poste.
    pub(super) fn recent_received(
        &mut self,
        session: SessionId,
        result: Result<Vec<(u64, String)>, String>,
        stop: crate::inference::Stop,
        remote: Option<(crate::inference::RemoteConfig, Arc<TokenGauge>)>,
    ) {
        if self.catch_up.asked.as_ref() != Some(&session) {
            return;
        }
        self.catch_up.asked = None;
        self.catch_up.stop = stop;
        self.catch_up.authorized = remote;
        if self.catch_up.stop.cancelled() {
            self.discard_cancelled();
            return;
        }
        if let Some(question) = self.catch_up.asking.take() {
            self.ask_engine(question, result);
            return;
        }
        let passages = match result {
            Ok(p) => p,
            Err(e) => {
                self.catch_up.result = Some(Err(e));
                return;
            }
        };
        let assistant = match self.assistant() {
            Ok(a) => a,
            Err(e) => {
                self.catch_up.result = Some(Err(e));
                return;
            }
        };
        let texts: Vec<String> = passages.iter().map(|(_, t)| t.clone()).collect();
        self.catch_up.passages = passages;
        self.catch_up.place = assistant.place();
        let (send, receive) = channel();
        let spawned = std::thread::Builder::new()
            .name("rattrapage".into())
            .spawn(move || {
                let place = assistant.place();
                let result = assistant.catch_up(&texts).map_err(|e| failure(e, &place));
                let _ = send.send(result);
            });
        match spawned {
            Ok(_) => self.catch_up.job = Some(receive),
            Err(e) => self.catch_up.result = Some(Err(e.to_string())),
        }
    }

    /// L02 · Envoie la question au moteur local avec les passages de la séance.
    fn ask_engine(&mut self, question: String, result: Result<Vec<(u64, String)>, String>) {
        let passages = match result {
            Ok(p) => p,
            Err(e) => {
                self.catch_up.history.push(Asked {
                    question,
                    answer: Err(e),
                    passages: Vec::new(),
                });
                return;
            }
        };
        let assistant = match self.assistant() {
            Ok(a) => a,
            Err(e) => {
                self.catch_up.history.push(Asked {
                    question,
                    answer: Err(e),
                    passages,
                });
                return;
            }
        };
        // Seuls les passages utiles partent : la réponse arrive bien plus vite.
        let passages = crate::inference::relevant_passages(&question, passages);
        let (send, receive) = channel();
        self.catch_up.asking = Some(question.clone());
        let spawned = std::thread::Builder::new()
            .name("question".into())
            .spawn(move || {
                let texts: Vec<String> = passages.iter().map(|(_, t)| t.clone()).collect();
                let place = assistant.place();
                let answer = assistant
                    .ask(&question, &texts)
                    .map_err(|e| failure(e, &place));
                let _ = send.send((passages, answer));
            });
        match spawned {
            Ok(_) => self.catch_up.answer_job = Some(receive),
            Err(e) => {
                let question = self.catch_up.asking.take().unwrap_or_default();
                self.catch_up.history.push(Asked {
                    question,
                    answer: Err(e.to_string()),
                    passages: Vec::new(),
                });
            }
        }
    }

    /// L02 · Champ de question et réponses de la séance.
    fn question_panel(&mut self, ui: &mut egui::Ui, session: &SessionId) {
        if let Some(job) = &self.catch_up.answer_job
            && let Ok((passages, answer)) = job.try_recv()
        {
            self.catch_up.answer_job = None;
            self.refresh_usage();
            let question = self.catch_up.asking.take().unwrap_or_default();
            self.catch_up.history.push(Asked {
                question,
                answer,
                passages,
            });
        }
        self.load_remote();
        let remote_host = self.remote_ready().and_then(|(s, _)| s.config.host());
        if let Some(host) = &remote_host {
            let local = self.local.is_some();
            ui.horizontal(|ui| {
                ui.label(RichText::new(t!("Calculer", "Compute")).size(super::theme::SECONDARY));
                ui.add_enabled_ui(local && !self.catch_up.busy(), |ui| {
                    egui::ComboBox::from_id_salt("assistant-voie")
                        .selected_text(if self.catch_up.remote || !local {
                            tf!("chez {host}", "at {host}")
                        } else {
                            t!("sur cet ordinateur", "on this computer").into()
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.catch_up.remote,
                                false,
                                t!("sur cet ordinateur", "on this computer"),
                            );
                            ui.selectable_value(
                                &mut self.catch_up.remote,
                                true,
                                tf!("chez {host}", "at {host}"),
                            );
                        })
                        .response
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                });
            });
        }
        let ready = self.assistant_available() && !self.catch_up.busy();
        let mut submit = std::mem::take(&mut self.catch_up.submit);
        // Bouton d'abord, à droite, puis le champ sur la place exacte qui reste : une largeur
        // estimée ferait grandir le panneau redimensionnable à chaque image.
        let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(
            row,
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                submit |= ui
                    .add_enabled(
                        ready && !self.catch_up.question.trim().is_empty(),
                        super::theme::secondary(ui, t!("Demander", "Ask")),
                    )
                    .clicked();
                let field = ui.add_enabled(
                    ready,
                    egui::TextEdit::singleline(&mut self.catch_up.question)
                        .hint_text(t!(
                            "Poser une question sur la réunion…",
                            "Ask a question about the meeting…"
                        ))
                        .desired_width(ui.available_width()),
                );
                submit |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            },
        );
        if submit && ready && !self.catch_up.question.trim().is_empty() {
            let question = std::mem::take(&mut self.catch_up.question);
            self.catch_up.asking = Some(question.trim().to_owned());
            self.catch_up.asked = Some(session.clone());
            if let Err(e) = self.send(Request::Recent {
                session: session.clone(),
                minutes: WHOLE,
                remote: self.chosen_provider(),
            }) {
                self.catch_up.asked = None;
                let question = self.catch_up.asking.take().unwrap_or_default();
                self.catch_up.history.push(Asked {
                    question,
                    answer: Err(e),
                    passages: Vec::new(),
                });
            }
        }
        if let Some(question) = &self.catch_up.asking {
            ui.label(
                RichText::new(tf!(
                    "« {question} » · réponse en cours…",
                    "“{question}” · answering…"
                ))
                .size(super::theme::SECONDARY),
            );
        }
        let p = theme::palette(ui.ctx());
        for asked in self.catch_up.history.iter().rev().take(3) {
            ui.label(
                RichText::new(&asked.question)
                    .size(super::theme::SECONDARY)
                    .strong(),
            );
            match &asked.answer {
                Err(e) => {
                    ui.colored_label(p.signal, e);
                }
                Ok(answer) => {
                    let cited: Vec<String> = answer
                        .passages
                        .iter()
                        .filter_map(|&i| asked.passages.get(i))
                        .map(|(ms, t)| format!("{}  {t}", clock(*ms)))
                        .collect();
                    let label = ui.label(RichText::new(&answer.text).size(super::theme::SECONDARY));
                    if !cited.is_empty() {
                        label.on_hover_text(cited.join("\n"));
                    }
                }
            }
        }
    }

    /// Bouton, choix de la période et résultat, en tête du verbatim.
    pub(super) fn catch_up_panel(&mut self, ui: &mut egui::Ui, session: &SessionId) {
        self.load_remote();
        // Sans moteur, un seul lien plutôt que des commandes grisées.
        if !self.assistant_available() && !self.catch_up.busy() {
            let p = theme::palette(ui.ctx());
            let open = ui
                .horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(t!(
                            "Questions et rattrapage :",
                            "Questions and catch-up:"
                        ))
                        .size(super::theme::SECONDARY)
                        .color(p.muted),
                    );
                    ui.link(t!("activer l'assistant…", "turn on the assistant…"))
                        .clicked()
                })
                .inner;
            if open {
                self.open_settings(super::settings::SettingsTab::Assistant);
            }
            return;
        }
        if self.catch_up.busy()
            && ui
                .small_button(t!("Annuler le traitement", "Cancel processing"))
                .clicked()
        {
            self.catch_up.stop.cancel();
            self.discard_cancelled();
        }
        self.question_panel(ui, session);
        self.summary_panel(ui, session);
    }

    fn summary_panel(&mut self, ui: &mut egui::Ui, session: &SessionId) {
        if let Some(job) = &self.catch_up.job
            && let Ok(result) = job.try_recv()
        {
            self.catch_up.job = None;
            self.catch_up.result = Some(result);
            self.refresh_usage();
        }
        let available = self.assistant_available();
        let state = &mut self.catch_up;
        if state.minutes == 0 {
            state.minutes = 10;
        }
        let p = theme::palette(ui.ctx());
        let mut ask = false;
        ui.horizontal(|ui| {
            let ready = available && !state.busy();
            let button = ui
                .add_enabled(
                    ready,
                    super::theme::secondary(ui, t!("Qu’ai-je manqué ?", "What did I miss?")),
                )
                .on_disabled_hover_text(if !available {
                    t!(
                        "Aucun moteur : configurez le moteur local ou un fournisseur.",
                        "No engine: set up the local engine or a provider."
                    )
                } else {
                    t!("Résumé en cours…", "Summarizing…")
                });
            ask = button.clicked();
            egui::ComboBox::from_id_salt("rattrapage-periode")
                .selected_text(format!("{} min", state.minutes))
                .width(70.)
                .show_ui(ui, |ui| {
                    for m in PERIODS {
                        ui.selectable_value(&mut state.minutes, m, format!("{m} min"));
                    }
                })
                .response
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if state.busy() {
                ui.spinner();
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(250));
            }
        });
        if ask {
            state.result = None;
            state.asked = Some(session.clone());
            let minutes = state.minutes;
            if let Err(e) = self.send(Request::Recent {
                session: session.clone(),
                minutes,
                remote: self.chosen_provider(),
            }) {
                self.catch_up.asked = None;
                self.catch_up.result = Some(Err(e));
            }
        }
        let state = &mut self.catch_up;
        let Some(result) = &state.result else { return };
        let mut close = false;
        egui::Frame::new()
            .fill(p.surface)
            .stroke(egui::Stroke::new(1., p.rule))
            .corner_radius(10.)
            .inner_margin(10)
            .show(ui, |ui| {
                // Bouton d'abord, à droite ; le titre prend la place restante, tronqué.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.small_button(t!("Fermer", "Close")).clicked();
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(tf!(
                                    "Les {} dernières minutes · {}",
                                    "Last {} minutes · {}",
                                    state.minutes,
                                    state.place
                                ))
                                .strong(),
                            )
                            .truncate(),
                        );
                    });
                });
                match result {
                    Err(e) => {
                        ui.colored_label(p.signal, e);
                    }
                    Ok(catch_up) => {
                        ui.label(&catch_up.summary);
                        for point in &catch_up.points {
                            let at = point
                                .passages
                                .first()
                                .and_then(|&i| state.passages.get(i))
                                .map(|(ms, _)| clock(*ms))
                                .unwrap_or_default();
                            let cited: Vec<&str> = point
                                .passages
                                .iter()
                                .filter_map(|&i| state.passages.get(i))
                                .map(|(_, t)| t.as_str())
                                .collect();
                            ui.label(
                                RichText::new(format!(
                                    "{} · {}  {}",
                                    kind_label(&point.kind),
                                    point.text,
                                    at
                                ))
                                .size(super::theme::SECONDARY),
                            )
                            .on_hover_text(cited.join("\n"));
                        }
                    }
                }
            });
        if close {
            state.result = None;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn horloge_et_libelles() {
        assert_eq!(super::clock(65_400), "01:05");
        assert_eq!(super::kind_label("question_ouverte"), "Question ouverte");
        assert_eq!(super::kind_label("autre"), "Point");
    }
}
