//! Relecture manuelle. L'original et son curseur appartiennent toujours à l'éditeur.
use super::provider::{RemoteForm, remote_transport};
use super::{Carnet, Request};
use crate::storage::{ReviewChoice, ReviewPage};
use carnet_core::{
    Decision, Inspection, NoteId, ProposalId, Review, SaveStatus, SegmentId, SourceRef,
};
use carnet_core::{synthesis, templates::Template};
use carnet_core::{t, tf};
use eframe::egui;

#[derive(Default)]
pub(super) struct Reading {
    pub visible: bool,
    page: Option<Box<ReviewPage>>,
    loading: bool,
    pub saving: bool,
    pub editing: Option<(ProposalId, String)>,
    pub error: Option<String>,
    version: Option<usize>,
    pub(super) template: Template,
    /// Réunion de l'agenda dont la note est ouverte : le gabarit choisi y sera retenu (L04).
    pub(super) meeting: Option<String>,
    /// Aperçu de synthèse reçu, ou demande en cours (`None` dans le résultat).
    synthesis: Option<Option<crate::storage::SynthesisPreview>>,
    pub(super) remote: RemoteForm,
}

/// L04 · Gabarits du poste. Ils survivent aux changements de note, contrairement à
/// l'état de relecture remis à zéro par `select`.
#[derive(Default)]
pub(super) struct TemplatePrefs {
    /// Gabarit proposé pour chaque nouvelle note.
    pub default: Template,
    /// Dernier gabarit choisi par réunion récurrente de l'agenda (UID iCal).
    pub by_meeting: std::collections::HashMap<String, Template>,
    /// Heures des passages cités écrites dans les nouveaux comptes rendus.
    pub stamps: bool,
}

impl TemplatePrefs {
    pub fn for_meeting(&self, uid: &str) -> Template {
        self.by_meeting.get(uid).copied().unwrap_or(self.default)
    }
}

/// Préfixe des préférences « gabarit retenu pour cette réunion de l'agenda ».
pub(super) const MEETING_PREFIX: &str = "gabarit_reunion:";
/// Préférence du gabarit par défaut.
pub(super) const DEFAULT_KEY: &str = "gabarit_defaut";

fn local_hint() -> &'static str {
    t!(
        "Prépare l'aperçu de toute la séance. Rien n'est lancé avant confirmation.",
        "Prepares a preview of the whole session. Nothing starts before you confirm."
    )
}
fn remote_hint() -> &'static str {
    t!(
        "Prépare l'aperçu du texte exact qui partira chez le fournisseur.",
        "Prepares a preview of the exact text that will be sent to the provider."
    )
}
fn remote_preview() -> &'static str {
    t!(
        "Texte exact qui partira vers",
        "Exact text that will be sent to"
    )
}

impl Reading {
    pub fn invalidate(&mut self) {
        self.page = None;
        self.version = None;
    }
}

impl Carnet {
    pub fn show_review(&mut self) {
        self.flush();
        self.show_home = false;
        self.show_verbatim = false;
        self.show_preview = false;
        self.reading.visible = true;
        self.request_review();
    }

    pub(super) fn request_review(&mut self) {
        let s = &self.reading;
        if !s.visible
            || self.show_verbatim
            || s.loading
            || s.saving
            || s.page.is_some()
            || s.error.is_some()
        {
            return;
        }
        let Some(note) = self.open_note().cloned() else {
            return;
        };
        match self.send(Request::ReadReview(note)) {
            Ok(()) => self.reading.loading = true,
            Err(e) => self.reading.error = Some(e),
        }
    }

    pub(super) fn reviewed(&mut self, note: NoteId, result: Result<Box<ReviewPage>, String>) {
        if self.open_note() != Some(&note) {
            return;
        }
        self.reading.loading = false;
        match result {
            Ok(page) => self.reading.page = Some(page),
            Err(e) => self.reading.error = Some(e),
        }
    }

    pub(super) fn synthesis_previewed(
        &mut self,
        session: carnet_core::SessionId,
        result: Result<crate::storage::SynthesisPreview, String>,
    ) {
        if self.current_session() != Some(&session) {
            return;
        }
        match result {
            Ok(preview) => self.reading.synthesis = Some(Some(preview)),
            Err(e) => {
                self.reading.synthesis = None;
                self.reading.error = Some(e);
            }
        }
    }

    fn synthesis_controls(&mut self, ui: &mut egui::Ui, running: bool, empty: bool) {
        let p = super::theme::palette(ui.ctx());
        let (Some(session), Some(note)) =
            (self.current_session().cloned(), self.open_note().cloned())
        else {
            return;
        };
        self.load_remote();
        let remote = self
            .reading
            .remote
            .saved
            .clone()
            .filter(|s| s.consent)
            .and_then(|s| s.config.endpoint().map(|e| (s, e)));
        let local = self.local.clone();
        let mut request = None;
        match &self.reading.synthesis {
            None if !running => {
                let mut configure = false;
                if empty {
                    ui.add_space(6.);
                    ui.label(
                        egui::RichText::new(t!("Pas encore de synthèse", "No summary yet"))
                            .strong()
                            .size(16.),
                    );
                    ui.label(
                        egui::RichText::new(t!("Zveno propose décisions, actions et questions à partir du verbatim, chacune avec sa source. Vous validez chaque ajout.", "Zveno suggests decisions, actions and questions from the transcript, each with its source. You approve every item."))
                            .size(super::theme::SECONDARY)
                            .color(p.muted),
                    );
                    ui.add_space(8.);
                }
                let capturing = self.capturing_into(&session);
                if capturing {
                    ui.label(
                        egui::RichText::new(t!("La synthèse se lance quand l’enregistrement est arrêté et le verbatim transcrit.", "You can summarize once the recording has stopped and the audio is transcribed."))
                            .size(super::theme::SECONDARY)
                            .color(p.muted),
                    );
                }
                if local.is_none() && remote.is_none() {
                    ui.label(
                        egui::RichText::new(t!(
                            "Aucun moteur de synthèse n'est configuré.",
                            "No summary engine is set up."
                        ))
                        .size(super::theme::SECONDARY)
                        .color(p.muted),
                    );
                    configure = ui
                        .link(t!("Régler l'assistant…", "Set up the assistant…"))
                        .clicked();
                }
                ui.horizontal_wrapped(|ui| {
                    if let Some(local) = &local
                        && ui
                            .add_enabled(
                                !capturing,
                                super::theme::secondary(
                                    ui,
                                    t!("Proposer des ajouts à valider", "Suggest items to approve"),
                                ),
                            )
                            .on_hover_text(local_hint())
                            .clicked()
                    {
                        request = Some(Request::PrepareSynthesis {
                            session: session.clone(),
                            note: note.clone(),
                            profile: local.profile(),
                        });
                    }
                    if let Some((settings, endpoint)) = &remote {
                        let host = endpoint
                            .trim_start_matches("https://")
                            .split('/')
                            .next()
                            .unwrap_or_default();
                        let label = tf!("Générer chez {host}", "Generate at {host}");
                        let button = if local.is_some() {
                            super::theme::secondary(ui, &label)
                        } else {
                            super::theme::primary(ui, &label)
                        };
                        if ui
                            .add_enabled(!capturing, button)
                            .on_hover_text(remote_hint())
                            .clicked()
                        {
                            request = Some(Request::PrepareSynthesis {
                                session: session.clone(),
                                note: note.clone(),
                                profile: crate::inference::Simulation {
                                    destination: endpoint.clone(),
                                    model: settings.config.model.clone(),
                                    max_input_bytes: 4 * 1024 * 1024,
                                    micro_euros_per_kb: 0,
                                },
                            });
                        }
                    }
                });
                if configure {
                    self.open_settings(super::settings::SettingsTab::Assistant);
                }
                if request.is_some() {
                    self.reading.synthesis = Some(None);
                }
            }
            None => {}
            Some(None) => {
                ui.small(t!("Préparation de l'aperçu…", "Preparing the preview…"));
            }
            Some(Some(preview)) => {
                let distant = preview.destination != crate::inference::LOCAL_DESTINATION;
                if distant {
                    let form = &self.reading.remote;
                    let left = form.monthly_tokens.saturating_sub(form.used);
                    ui.colored_label(
                        p.accent,
                        tf!(
                            "{} {} · modèle {} · {} sources · environ {} tokens, {} restants",
                            "{} {} · model {} · {} sources · about {} tokens, {} left",
                            remote_preview(),
                            preview.destination,
                            preview.model,
                            preview.sources,
                            preview.estimated_tokens,
                            left
                        ),
                    );
                } else {
                    ui.label(tf!(
                        "Texte exact analysé sur cet ordinateur · {} sources · {} · rien ne quitte le poste", "Exact text analyzed on this computer · {} sources · {} · nothing leaves it",
                        preview.sources, preview.model
                    ));
                }
                egui::ScrollArea::vertical()
                    .id_salt("apercu-synthese")
                    .max_height(180.0)
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(&preview.text).small().monospace());
                    });
                ui.horizontal(|ui| {
                    let launch = if distant {
                        t!("Envoyer et lancer", "Send and start")
                    } else {
                        t!("Lancer la synthèse", "Start summary")
                    };
                    if ui.add(super::theme::primary(ui, launch)).clicked() {
                        let engine = if distant {
                            crate::storage::Engine::Remote(Box::new(remote_transport))
                        } else if let Some(local) = &local {
                            crate::storage::Engine::Local(local.clone())
                        } else {
                            return;
                        };
                        request = Some(Request::ConfirmSynthesis {
                            session: session.clone(),
                            engine,
                        });
                    }
                    if ui.button(t!("Annuler", "Cancel")).clicked() {
                        request = Some(Request::RefuseSynthesis(session.clone()));
                    }
                });
            }
        }
        if let Some(request) = request {
            // Séance enregistrée avant que le carnet ne marque les fins : sans capture en
            // cours, elle est terminée. Envoyé avant l'aperçu, dans la même file.
            if let Request::PrepareSynthesis { session, .. } = &request
                && !self.capturing_into(session)
                && let Err(e) = self.send(Request::EndSession {
                    session: session.clone(),
                    ended_utc_ms: super::now_ms(),
                })
            {
                self.reading.error = Some(e);
            }
            if matches!(
                request,
                Request::ConfirmSynthesis { .. } | Request::RefuseSynthesis(_)
            ) {
                self.reading.synthesis = None;
            }
            let reload = matches!(request, Request::ConfirmSynthesis { .. });
            if let Err(e) = self.send(request) {
                self.reading.synthesis = None;
                self.reading.error = Some(e);
            } else if reload {
                // Consommation relue après le lancement, puis à la fin via l'accusé.
                self.reading.remote.loaded = false;
                self.reading.remote.asked = false;
            }
        }
        ui.separator();
    }

    pub(super) fn decided(&mut self, note: NoteId, result: Result<(), String>) {
        if self.open_note() != Some(&note) {
            return;
        }
        self.reading.saving = false;
        match result {
            Ok(()) => {
                self.reading.editing = None;
                self.reading.invalidate();
                self.export = None;
            }
            Err(e) => self.reading.error = Some(e),
        }
    }

    pub(super) fn review_panel(&mut self, ui: &mut egui::Ui) {
        let status = self.status();
        // La synthèse alimente la relecture : elle se prépare en tête du panneau.
        let running = self.reading.page.as_ref().is_some_and(|p| p.running);
        let empty = self
            .reading
            .page
            .as_ref()
            .is_none_or(|p| p.items.is_empty());
        let state = &mut self.reading;
        ui.horizontal_wrapped(|ui| {
            ui.heading(t!("Relecture", "Review"));
            if ui.small_button(t!("Replier", "Collapse")).clicked() {
                state.visible = false;
            }
        });
        self.report_controls(ui);
        self.synthesis_controls(ui, running, empty);
        let state = &mut self.reading;
        if let Some(message) = &state.error {
            ui.colored_label(ui.visuals().error_fg_color, message);
        }
        let Some(page) = &state.page else {
            if state.loading {
                ui.small(t!("Chargement…", "Loading…"));
            }
            return;
        };
        if let Some(message) = &page.job {
            ui.label(message);
            if page.running
                && let Some(progress) = &page.progress
            {
                let (done, total) = progress.get();
                if total > 0 {
                    ui.add(
                        egui::ProgressBar::new(done as f32 / total as f32)
                            .desired_width(240.0)
                            .text(tf!(
                                "Tranche {} sur {total}",
                                "Part {} of {total}",
                                (done + 1).min(total)
                            )),
                    );
                }
                // Les atomiques avancent sans accusé : relire régulièrement.
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(500));
            }
            if page.running
                && ui
                    .button(t!("Annuler la synthèse", "Cancel summary"))
                    .clicked()
            {
                if let Some(session) = self.current_session().cloned()
                    && let Err(e) = self.send(Request::CancelJob(session))
                {
                    self.reading.error = Some(e);
                }
                return;
            }
        }
        let ready = matches!(status,Some(SaveStatus::Saved(rev)) if rev==page.base);
        if ready
            && let Some(segment) = super::report::proofs(
                ui,
                t!("Sources du compte rendu", "Summary sources"),
                &page.report,
            )
        {
            self.jump_to_proof(segment);
            return;
        }
        if !ready && (!page.items.is_empty() || !page.report.is_empty()) {
            let idle = !state.loading && !state.saving;
            let refresh = ui
                .horizontal_wrapped(|ui| {
                    ui.label(t!(
                        "La note a changé depuis la synthèse.",
                        "The note has changed since the summary."
                    ));
                    ui.add_enabled(idle, egui::Button::new(t!("Actualiser", "Refresh")))
                        .clicked()
                })
                .inner;
            if refresh {
                state.error = None;
                state.invalidate();
                return;
            }
        }
        if page.items.is_empty() && page.history.is_empty() {
            // L'état vide est déjà présenté par les commandes de synthèse.
            return;
        }
        let mut panel = Panel {
            ready,
            saving: state.saving,
            editing: &mut state.editing,
            template: state.template,
            action: None,
            jump: None,
        };
        egui::ScrollArea::vertical()
            .id_salt(("relecture", page.note.as_str()))
            .show(ui, |ui| {
                if history(ui, page, &mut state.version) {
                    return;
                }
                ui.add_enabled_ui(panel.editing.is_none() && !panel.saving, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for template in Template::ALL {
                            ui.selectable_value(&mut panel.template, template, template.name());
                        }
                    });
                });
                let plan = page
                    .plans
                    .iter()
                    .find(|p| p.template == panel.template)
                    .unwrap();
                // Rubriques vides masquées : seules celles qui ont des ajouts apparaissent.
                if plan.sections.iter().all(|s| s.items.is_empty()) {
                    ui.add_space(6.);
                    ui.label(
                        egui::RichText::new(t!(
                            "Aucun ajout pour ce gabarit.",
                            "No items for this template."
                        ))
                        .color(super::theme::palette(ui.ctx()).muted),
                    );
                }
                for section in plan.sections.iter().filter(|s| !s.items.is_empty()) {
                    ui.separator();
                    ui.strong(&section.title);
                    for &index in &section.items {
                        panel.item(ui, page, &page.items[index]);
                    }
                }
                if plan.template == Template::Individual {
                    ui.separator();
                    ui.strong(t!("Annotations privées", "Private annotations"));
                    ui.small(tf!(
                        "{} bloc(s) dans l’original, conservés localement",
                        "{} block(s) in the original, kept locally",
                        plan.private_count
                    ));
                }
                if plan.withdrawn > 0 {
                    ui.small(tf!(
                        "{} ajout(s) ignoré(s)",
                        "{} item(s) dismissed",
                        plan.withdrawn
                    ));
                }
            });
        let Panel {
            action,
            jump,
            template: chosen,
            ..
        } = panel;
        if self.reading.template != chosen
            && let Some(uid) = self.reading.meeting.clone()
        {
            self.templates.by_meeting.insert(uid.clone(), chosen);
            self.save_preference(&format!("{MEETING_PREFIX}{uid}"), chosen.key());
        }
        self.reading.template = chosen;
        if let Some(segment) = jump {
            self.jump_to_proof(segment);
        } else if let Some(choice) = action {
            match self.send(Request::Decide(choice)) {
                Ok(()) => self.reading.saving = true,
                Err(e) => self.reading.error = Some(e),
            }
        }
    }

    fn jump_to_proof(&mut self, segment: SegmentId) {
        self.show_transcript(Some(segment));
    }
}

fn history(ui: &mut egui::Ui, page: &ReviewPage, version: &mut Option<usize>) -> bool {
    ui.collapsing(t!("Note d'origine", "Original note"), |ui| {
        ui.label(&page.original);
    });
    if !page.history.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut *version, None, t!("Propositions", "Suggestions"));
            for (i, v) in page.history.iter().enumerate() {
                ui.selectable_value(
                    &mut *version,
                    Some(i),
                    tf!("Lecture {}", "Reading {}", v.number.get()),
                );
            }
        });
    }
    if let Some(index) = *version {
        let v = &page.history[index];
        if let Some(name) = &v.template {
            ui.small(name);
        }
        ui.small(format!(
            "Note v{} · {}",
            v.base.get(),
            v.parent
                .map_or(t!("première lecture", "first reading").into(), |n| tf!(
                    "après lecture {}",
                    "after reading {}",
                    n.get()
                ))
        ));
        ui.label(&page.originals[&v.base]);
        for r in &page.history[..=index] {
            let Some(id) = &r.proposal else {
                ui.small(t!(
                    "Preuve introuvable · ajout retiré",
                    "Source not found · item removed"
                ));
                continue;
            };
            let Some(Inspection::Visible { proposal, proofs }) = page
                .items
                .iter()
                .find(|i| matches!(i,Inspection::Visible{proposal,..} if proposal.id()==id))
            else {
                continue;
            };
            if proposal.review() != Review::Accepted {
                continue;
            }
            if proofs.iter().any(|p| p.changed.is_some()) {
                ui.small(t!(
                    "Preuve modifiée · à revoir",
                    "Source changed · to review"
                ));
            } else {
                ui.label(r.replacement.as_deref().unwrap_or(proposal.text()));
            }
        }
        return true;
    }

    false
}

struct Panel<'a> {
    ready: bool,
    saving: bool,
    editing: &'a mut Option<(ProposalId, String)>,
    template: Template,
    action: Option<ReviewChoice>,
    jump: Option<SegmentId>,
}

impl Panel<'_> {
    fn item(&mut self, ui: &mut egui::Ui, page: &ReviewPage, item: &Inspection) {
        let Inspection::Visible { proposal, proofs } = item else {
            ui.label(t!(
                "Preuve introuvable ou privée · ajout masqué",
                "Source missing or private · item hidden"
            ));
            return;
        };
        if proposal.review() == Review::Rejected {
            ui.small(t!("Ajout ignoré", "Item dismissed"));
            return;
        }
        let id = proposal.id();
        ui.push_id(id.as_str(), |ui| {
            let changed = item.current().is_none();
            if changed {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    t!("À revoir · source modifiée", "To review · source changed"),
                );
            }
            if proposal.review() == Review::Accepted {
                ui.small(t!("Accepté", "Accepted"));
                if let Some(text) = page
                    .history
                    .iter()
                    .find(|r| r.proposal.as_ref() == Some(id))
                    .and_then(|r| r.replacement.as_deref())
                {
                    ui.strong(text);
                    ui.small(t!("Proposition initiale", "Original suggestion"));
                }
            }
            if !synthesis::warnings(proposal).is_empty() {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    t!(
                        "Vérifiez le sens de la citation avant de valider.",
                        "Check what the quote means before approving."
                    ),
                );
            }
            ui.label(proposal.text());
            for (e, proof) in proposal.evidence().iter().zip(proofs) {
                match &e.source {
                    SourceRef::Segment { segment, revision } => {
                        let ms = proof.start_ms.unwrap_or_default();
                        let label = tf!(
                            "Voir {:02}:{:02} · v{}",
                            "View {:02}:{:02} · v{}",
                            ms / 60000,
                            ms / 1000 % 60,
                            revision.get()
                        );
                        if ui.link(label).clicked() {
                            self.jump = Some(segment.clone());
                        }
                    }
                    SourceRef::Block {
                        note,
                        block,
                        revision,
                    } => {
                        ui.small(format!(
                            "{} · {} · v{}",
                            note.as_str(),
                            block.as_str(),
                            revision.get()
                        ));
                    }
                }
                ui.label(tf!("« {} »", "“{}”", e.quote));
                if let Some((rev, text)) = &proof.changed {
                    ui.small(tf!(
                        "Version actuelle · v{}",
                        "Current version · v{}",
                        rev.get()
                    ));
                    ui.label(text);
                }
            }
            if proposal.review() != Review::Pending {
                return;
            }
            let edit = self.editing.as_ref().is_some_and(|(key, _)| key == id);
            let can_decide = self.ready && !changed && !self.saving;
            let mut choose = |decision, replacement| {
                self.action = Some(ReviewChoice {
                    template: self.template,
                    note: page.note.clone(),
                    base: page.base,
                    parent: page.parent(),
                    proposal: id.clone(),
                    decision,
                    replacement,
                });
            };
            if edit {
                let (_, text) = self.editing.as_mut().unwrap();
                let mut cancel = false;
                ui.add_enabled_ui(!self.saving, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(2),
                    );
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add_enabled(
                                can_decide && !text.trim().is_empty(),
                                super::theme::primary(ui, t!("Valider l’ajout", "Approve item")),
                            )
                            .clicked()
                        {
                            choose(Decision::Accept, Some(text.clone()));
                        }
                        cancel = ui.button(t!("Annuler", "Cancel")).clicked();
                    });
                });
                if cancel {
                    *self.editing = None;
                }
            } else if !changed {
                ui.add_enabled_ui(can_decide && self.editing.is_none(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .add(super::theme::primary(ui, t!("Accepter", "Accept")))
                            .clicked()
                        {
                            choose(Decision::Accept, None);
                        }
                        if ui.button(t!("Modifier", "Edit")).clicked() {
                            *self.editing = Some((id.clone(), proposal.text().to_owned()));
                        }
                        if ui.button(t!("Ignorer", "Dismiss")).clicked() {
                            choose(Decision::Reject, None);
                        }
                    });
                });
            }
        });
    }
}

impl Carnet {
    /// Gabarit affiché par la relecture de la note ouverte.
    pub fn review_template(&self) -> Template {
        self.reading.template
    }

    /// L04 · Gabarit proposé à l'ouverture de la relecture, sauf réunion récurrente déjà réglée.
    pub(super) fn template_settings(&mut self, ui: &mut egui::Ui) {
        super::theme::section(
            ui,
            t!("Gabarit de compte rendu", "Summary template"),
            t!(
                "Gabarit proposé pour chaque nouvelle note. Pour une réunion récurrente de l'agenda, Zveno reprend le dernier gabarit choisi pour elle.",
                "Template offered for each new note. For a recurring calendar meeting, Zveno reuses the last template chosen for it."
            ),
        );
        let before = self.templates.default;
        ui.horizontal_wrapped(|ui| {
            for template in Template::ALL {
                ui.selectable_value(&mut self.templates.default, template, template.name());
            }
        });
        let chosen = self.templates.default;
        if chosen != before {
            if self.reading.meeting.is_none() {
                self.reading.template = chosen;
            }
            self.save_preference(DEFAULT_KEY, chosen.key());
        }
        ui.add_space(6.);
        if super::theme::checkbox(
            ui,
            true,
            &mut self.templates.stamps,
            t!(
                "Écrire l’heure des passages cités dans le compte rendu",
                "Write the time of cited passages in the summary"
            ),
        )
        .on_hover_text(t!(
            "Pour les prochains comptes rendus. Les sources restent accessibles dans la relecture.",
            "Applies to future summaries. Sources stay available in the review panel."
        ))
        .changed()
        {
            let value = if self.templates.stamps { "oui" } else { "non" };
            self.save_preference(crate::inference::report::STAMPS_KEY, value);
        }
    }
}
