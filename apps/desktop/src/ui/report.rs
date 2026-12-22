//! L'écrivain détient le résultat jusqu'à l'insertion. Chaque note peut proposer
//! une comparaison, même après redémarrage et sans moteur installé.
use super::{Carnet, Request, theme};
use crate::storage::{InsertedReport, ReportError, ReportState};
use carnet_core::{t, tf};

fn message(error: ReportError) -> String {
    use carnet_application::Error;
    match error {
        ReportError::Service(Error::Empty) => t!("Rien n’a été transcrit dans cette séance.", "Nothing was transcribed in this session.").into(),
        ReportError::Service(Error::Stale) => {
            t!("La note ou le compte rendu a changé. Vérifiez la version actuelle.", "The note or the summary has changed. Check the current version.").into()
        }
        ReportError::Service(Error::Storage(e)) => {
            tf!("Écriture du compte rendu interrompue ({e}).", "Writing the summary was interrupted ({e}).")
        }
        ReportError::Worker => t!("Le travail de rédaction s’est arrêté.", "The writing task stopped.").into(),
        ReportError::Engine(crate::inference::TransportError::InvalidResponse) => {
            t!("Réponse ou citations invalides. La note est conservée. Vérifiez le verbatim avant de réessayer.", "Invalid response or citations. Your note is unchanged. Check the transcript before trying again.").into()
        }
        ReportError::Engine(_) => {
            t!("Rédaction interrompue. Vérifiez le moteur et le format de sa réponse.", "Writing interrupted. Check the engine and the format of its response.").into()
        }
    }
}
use carnet_core::{NoteId, RevisionNumber, SaveStatus, SessionId};
use eframe::egui;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(super) struct State {
    views: BTreeMap<NoteId, ReportState>,
    waiting: BTreeSet<NoteId>,
    errors: BTreeMap<NoteId, String>,
}

impl Carnet {
    pub(super) fn invalidate_report(&mut self, session: &SessionId) {
        for entry in self.entries.iter().filter(|e| &e.session == session) {
            self.report.views.remove(&entry.id);
            self.report.errors.remove(&entry.id);
        }
    }

    pub(super) fn report_running_for(&self, note: &NoteId) -> bool {
        matches!(self.report.views.get(note), Some(ReportState::Running(_)))
    }

    pub(super) fn start_report(&mut self, session: SessionId, note: NoteId) {
        let Some(local) = self.local.clone() else {
            return;
        };
        if self.report.waiting.contains(&note)
            || matches!(
                self.report.views.get(&note),
                Some(ReportState::Ready { .. } | ReportState::Running(_))
            )
        {
            return;
        }
        self.flush();
        self.submit_report(
            note.clone(),
            Request::StartReport {
                session,
                note,
                local,
            },
        );
    }

    fn submit_report(&mut self, note: NoteId, request: Request) {
        self.report.errors.remove(&note);
        match self.send(request) {
            Ok(()) => {
                self.report.waiting.insert(note);
            }
            Err(e) => {
                self.report.errors.insert(note, e);
            }
        }
    }

    pub(super) fn report_received(
        &mut self,
        note: NoteId,
        result: Result<ReportState, ReportError>,
    ) {
        self.report.waiting.remove(&note);
        self.report.views.remove(&note);
        if !self.entries.iter().any(|e| e.id == note) {
            return;
        }
        match result {
            Ok(ReportState::Removed) => {}
            Ok(state) => {
                self.report.views.insert(note, state);
            }
            Err(e) => {
                self.report.errors.insert(note, message(e));
            }
        }
    }

    pub(super) fn report_inserted(
        &mut self,
        note: NoteId,
        result: Result<InsertedReport, ReportError>,
    ) {
        self.report.waiting.remove(&note);
        match result {
            Err(e) => {
                self.report.errors.insert(note, message(e));
            }
            Ok(done) => {
                self.report.views.remove(&note);
                self.search.invalidate();
                let open = self.open_note() == Some(&note);
                if open {
                    self.reading.invalidate();
                }
                let editor = if open {
                    self.open.as_mut()
                } else {
                    self.others.get_mut(&note)
                };
                if let Some(editor) = editor {
                    // Une frappe intervenue pendant le commit garde la priorité.
                    if editor.draft.status() == SaveStatus::Saved(done.parent) {
                        let seq = editor.draft.edit(done.text);
                        editor.draft.acknowledge(seq, Ok(done.revision));
                    } else {
                        self.report.errors.insert(note,t!("La note a changé pendant l’insertion. Votre saisie est conservée. Le compte rendu figure dans la révision précédente.", "The note changed while the summary was being added. Your text is kept. The summary is in the previous revision.").into());
                    }
                }
            }
        }
    }

    fn saved_version(&self, note: &NoteId) -> Option<RevisionNumber> {
        let editor = self
            .open
            .as_ref()
            .filter(|e| &e.id == note)
            .or_else(|| self.others.get(note))?;
        match editor.draft.status() {
            SaveStatus::Saved(n) => Some(n),
            _ => None,
        }
    }

    /// Une note fermée a aussi son éditeur et sa révision. Aucun remplacement
    /// automatique si une frappe, un échec ou une origine ambiguë demande une revue.
    pub(super) fn report_events(&mut self) {
        let mut ready = Vec::new();
        for (note, state) in &self.report.views {
            if let ReportState::Ready {
                generation,
                base,
                compare: false,
                ..
            } = state
                && !self.report.waiting.contains(note)
                && !self.report.errors.contains_key(note)
                && self.saved_version(note) == Some(*base)
            {
                ready.push((note.clone(), generation.clone(), *base));
            }
        }
        for (note, generation, expected) in ready {
            self.submit_report(
                note.clone(),
                Request::InsertReport {
                    note,
                    generation,
                    expected,
                    append: false,
                },
            );
        }
    }

    pub(super) fn report_notice(&mut self, ui: &mut egui::Ui) {
        if self.browsing() || self.devices.visible || (self.reading.visible && !self.show_verbatim)
        {
            return;
        }
        let Some(note) = self.open_note() else { return };
        if self.report.waiting.contains(note) {
            return;
        }
        let message = if self.report.errors.contains_key(note) {
            t!("Compte rendu à vérifier.", "Summary to check.")
        } else {
            match self.report.views.get(note) {
                Some(ReportState::Ready { .. }) => t!(
                    "Compte rendu prêt à comparer avec votre note.",
                    "Summary ready to compare with your note."
                ),
                Some(ReportState::Interrupted) => {
                    t!(
                        "Rédaction interrompue. Aucune relance automatique.",
                        "Writing interrupted. No automatic retry."
                    )
                }
                _ => return,
            }
        };
        theme::banner(
            ui,
            "relecture-rapport",
            theme::palette(ui.ctx()).accent_soft,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(message);
                    if ui.link(t!("Ouvrir la relecture", "Open review")).clicked() {
                        self.show_review();
                    }
                });
            },
        );
    }

    pub(super) fn report_banner(&self, ui: &mut egui::Ui) {
        let Some(ReportState::Running(progress)) =
            self.open_note().and_then(|n| self.report.views.get(n))
        else {
            return;
        };
        let (done, total) = progress.get();
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            if total == 0 {
                ui.label(t!("Préparation du compte rendu…", "Preparing the summary…"));
            } else {
                ui.label(tf!(
                    "Rédaction sur cet ordinateur · étape {} sur {total}",
                    "Writing on this computer · step {} of {total}",
                    (done + 1).min(total)
                ));
            }
            if ui.small_button(t!("Annuler", "Cancel")).clicked() {
                progress.stop.cancel();
            }
        });
    }

    pub(super) fn report_controls(&mut self, ui: &mut egui::Ui) {
        let (Some(session), Some(note)) =
            (self.current_session().cloned(), self.open_note().cloned())
        else {
            return;
        };
        let busy = self.report.waiting.contains(&note)
            || self.capturing_into(&session)
            || self.report_running_for(&note);
        if let Some(e) = self.report.errors.get(&note) {
            ui.colored_label(theme::palette(ui.ctx()).signal, e);
        }
        if let Some(ReportState::Ready {
            text,
            generation,
            lines,
            ..
        }) = self.report.views.get(&note)
        {
            let generation = generation.clone();
            ui.strong(t!(
                "Comparer avant d’ajouter le compte rendu",
                "Compare before adding the summary"
            ));
            egui::ScrollArea::vertical()
                .max_height(240.)
                .id_salt("comparer-rapport")
                .show(ui, |ui| {
                    ui.strong(t!("Note actuelle", "Current note"));
                    ui.label(self.text().unwrap_or_default());
                    ui.separator();
                    ui.strong(t!("Nouvelle version", "New version"));
                    ui.label(text);
                });
            if let Some(segment) = proofs(
                ui,
                t!(
                    "Sources de la nouvelle version",
                    "Sources of the new version"
                ),
                lines,
            ) {
                self.show_transcript(Some(segment));
                return;
            }
            let expected = self.saved_version(&note);
            if ui
                .add_enabled(
                    !busy && expected.is_some(),
                    theme::primary(ui, t!("Ajouter à la suite", "Append")),
                )
                .clicked()
                && let Some(expected) = expected
            {
                self.submit_report(
                    note.clone(),
                    Request::InsertReport {
                        note,
                        generation,
                        expected,
                        append: true,
                    },
                );
            } else if ui
                .add_enabled(
                    !busy,
                    theme::secondary(ui, t!("Garder seulement ma note", "Keep only my note")),
                )
                .clicked()
            {
                self.submit_report(note.clone(), Request::DiscardReport { note, generation });
            }
            return;
        }
        if matches!(self.report.views.get(&note), Some(ReportState::Interrupted)) {
            ui.label(t!(
                "Rédaction interrompue. Aucune relance automatique.",
                "Writing interrupted. No automatic retry."
            ));
        }
        if self.local.is_some() && ui
            .add_enabled(!busy,theme::primary(ui,t!("Rédiger le compte rendu", "Write the summary")))
            .on_hover_text(t!("Calcul sur cet ordinateur à partir du verbatim et de vos notes. Les modifications manuelles sont conservées.", "Computed on this computer from the transcript and your notes. Manual edits are kept."))
            .clicked()
        {
            match self.send(Request::EndSession{
                session:session.clone(),
                ended_utc_ms:super::now_ms(),
            }){
                Ok(())=>self.start_report(session,note),
                Err(e)=>self.errors.push(e),
            }
        }
        ui.add_space(6.);
    }
}

pub(super) fn proofs(
    ui: &mut egui::Ui,
    title: &str,
    lines: &[crate::storage::ReportLine],
) -> Option<carnet_core::SegmentId> {
    use carnet_core::report::timestamp;
    if lines.is_empty() {
        return None;
    }
    let mut jump = None;
    let stale = lines
        .iter()
        .filter(|l| l.proofs.iter().any(|p| !p.current))
        .count();
    if stale > 0 {
        ui.colored_label(
            theme::palette(ui.ctx()).signal,
            tf!(
                "{stale} point(s) à vérifier après correction du verbatim.",
                "{stale} point(s) to check after the transcript was corrected."
            ),
        );
    }
    egui::CollapsingHeader::new(format!("{title} · {}", lines.len()))
        .id_salt(title)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt(title)
                .max_height(240.)
                .show(ui, |ui| {
                    for (i, line) in lines.iter().enumerate() {
                        ui.push_id(i, |ui| {
                            ui.label(&line.label);
                            ui.horizontal_wrapped(|ui| {
                                for proof in &line.proofs {
                                    let citation = &proof.citation;
                                    let mut label = timestamp(citation.start_ms);
                                    if let Some(end) = proof.end_ms {
                                        label.push_str(&format!(" – {}", timestamp(end)));
                                    }
                                    if !proof.current {
                                        ui.weak(tf!(
                                            "{label} · source corrigée",
                                            "{label} · source corrected"
                                        ));
                                    } else if ui
                                        .link(&label)
                                        .on_hover_text(t!(
                                            "Ouvrir ce passage du verbatim",
                                            "Open this transcript passage"
                                        ))
                                        .clicked()
                                    {
                                        jump = Some(citation.segment.clone());
                                    }
                                }
                            });
                            ui.separator();
                        });
                    }
                });
        });
    jump
}
