//! L'écrivain détient le résultat jusqu'à l'insertion. Chaque note peut proposer
//! une comparaison, même après redémarrage et sans moteur installé.
use super::{Request, Zveno, theme};
use crate::i18n::tr;
use crate::storage::{InsertedReport, ReportError, ReportState};

fn message(error: ReportError) -> String {
    use zveno_application::Error;
    match error {
        ReportError::Service(Error::Empty) => tr!("summary-nothing-transcribed").into(),
        ReportError::Service(Error::Stale) => tr!("summary-changed").into(),
        ReportError::Service(Error::Storage(e)) => {
            tr!("summary-writing-error", error = e.to_string())
        }
        ReportError::Worker => tr!("summary-task-stopped").into(),
        ReportError::Engine(crate::inference::TransportError::InvalidResponse) => {
            tr!("summary-model-failed").into()
        }
        ReportError::Engine(_) => tr!("summary-interrupted-engine").into(),
    }
}
use eframe::egui;
use std::collections::{BTreeMap, BTreeSet};
use zveno_core::{NoteId, RevisionNumber, SaveStatus, SessionId};

#[derive(Default)]
pub(super) struct State {
    views: BTreeMap<NoteId, ReportState>,
    waiting: BTreeSet<NoteId>,
    errors: BTreeMap<NoteId, String>,
}

impl Zveno {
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
                        self.report
                            .errors
                            .insert(note, tr!("summary-note-changed").into());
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
            self.insert_report(note, generation, expected, false);
        }
    }

    fn insert_report(
        &mut self,
        note: NoteId,
        generation: String,
        expected: RevisionNumber,
        append: bool,
    ) {
        self.submit_report(
            note.clone(),
            Request::InsertReport {
                note,
                generation,
                expected,
                append,
            },
        );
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
            tr!("summary-to-check")
        } else {
            match self.report.views.get(note) {
                Some(ReportState::Ready { .. }) => tr!("summary-to-compare"),
                Some(ReportState::Interrupted) => {
                    tr!("summary-interrupted")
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
                    if ui.link(tr!("summary-open-review")).clicked() {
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
                ui.label(tr!("summary-preparing"));
            } else {
                ui.label(tr!(
                    "summary-step",
                    step = (done + 1).min(total),
                    total = total
                ));
            }
            if ui.small_button(tr!("cancel")).clicked() {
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
            ui.strong(tr!("summary-compare"));
            egui::ScrollArea::vertical()
                .max_height(240.)
                .id_salt("comparer-rapport")
                .show(ui, |ui| {
                    ui.strong(tr!("summary-current-note"));
                    ui.label(self.text().unwrap_or_default());
                    ui.separator();
                    ui.strong(tr!("summary-new-version"));
                    ui.label(text);
                });
            if let Some(segment) = proofs(ui, tr!("summary-new-sources"), lines) {
                self.show_transcript(Some(segment));
                return;
            }
            let expected = self.saved_version(&note);
            if ui
                .add_enabled(
                    !busy && expected.is_some(),
                    theme::primary(ui, tr!("summary-append")),
                )
                .clicked()
                && let Some(expected) = expected
            {
                self.insert_report(note, generation, expected, true);
            } else if ui
                .add_enabled(!busy, theme::secondary(ui, tr!("summary-keep-note")))
                .clicked()
            {
                self.submit_report(note.clone(), Request::DiscardReport { note, generation });
            }
            return;
        }
        if matches!(self.report.views.get(&note), Some(ReportState::Interrupted)) {
            ui.label(tr!("summary-interrupted"));
        }
        if self.local.is_some()
            && ui
                .add_enabled(!busy, theme::primary(ui, tr!("summary-write")))
                .on_hover_text(tr!("summary-write-help"))
                .clicked()
        {
            match self.send(Request::EndSession {
                session: session.clone(),
                ended_utc_ms: super::now_ms(),
            }) {
                Ok(()) => self.start_report(session, note),
                Err(e) => self.errors.push(e),
            }
        }
        ui.add_space(6.);
    }
}

pub(super) fn proofs(
    ui: &mut egui::Ui,
    title: &str,
    lines: &[crate::storage::ReportLine],
) -> Option<zveno_core::SegmentId> {
    use zveno_core::report::timestamp;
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
            tr!("summary-stale", count = stale),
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
                                        ui.weak(tr!("summary-source-corrected", label = label));
                                    } else if ui
                                        .link(&label)
                                        .on_hover_text(tr!("open-passage"))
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
