//! Aiguillage des accusés du thread de sauvegarde vers chaque partie de l'interface.
//! Lus à chaque image sans attendre (`Carnet::tick`).
use super::*;
use carnet_core::{t, tf};

impl Carnet {
    pub(super) fn on_ack(&mut self, ack: Ack, now: Instant) {
        match ack {
            Ack::JobChanged { session, result } => {
                self.refresh_usage();
                if self.current_session() == Some(&session) {
                    self.reading.invalidate();
                    if let Err(e) = result {
                        self.reading.error = Some(e);
                    }
                }
            }
            Ack::Live {
                session,
                stage,
                result,
            } => self.live_received(session, stage, result),
            Ack::SynthesisPreview { session, result } => self.synthesis_previewed(session, result),
            Ack::Balance(result) => match result {
                Ok(balance) => {
                    self.reading.remote.used = balance.total();
                    self.reading.remote.balance = balance;
                }
                Err(e) => self.reading.remote.status = Some(e),
            },
            Ack::Remote { result } => self.remote_received(result),
            Ack::KeySaved { result } => self.key_saved(result),
            Ack::Recent {
                session,
                result,
                stop,
                remote,
                ..
            } => self.recent_received(session, result, stop, remote),
            Ack::Report { note, result } => self.report_received(note, result),
            Ack::InsertedReport { note, result } => self.report_inserted(note, result),
            Ack::CaptureMarked { session, result } => self.capture_marked(session, result),
            Ack::CaptureFinished { session, result } => {
                self.capture_finished(&session, result, now)
            }
            Ack::MeetingLinked { result }
            | Ack::SessionMarked { result }
            | Ack::PreferenceSaved { result } => {
                if let Err(e) = result {
                    self.errors.push(e);
                }
            }
            Ack::AgendaLinkSaved { result } => {
                self.agenda_status = Some(match result {
                    Ok(()) => {
                        if let Some(agenda) = &self.agenda {
                            agenda.reload();
                        }
                        t!(
                            "Lien rangé dans le trousseau. Lecture de l’agenda…",
                            "Link stored in the keyring. Reading the calendar…"
                        )
                        .into()
                    }
                    Err(e) => e,
                });
            }
            Ack::AgendaLinkDeleted { result } => {
                self.agenda_status = Some(match result {
                    Ok(()) => {
                        if let Some(agenda) = &self.agenda {
                            agenda.reload();
                        }
                        t!(
                            "Lien supprimé du trousseau.",
                            "Link removed from the keyring."
                        )
                        .into()
                    }
                    Err(e) => e,
                });
            }
            Ack::Review { note, result } => self.reviewed(note, result),
            Ack::Decided { note, result } => self.decided(note, result),
            Ack::Timeline { session, result } => self.timeline_received(session, result),
            Ack::PassageChanged { session, result } => {
                if result.is_ok() {
                    self.invalidate_report(&session);
                }
                self.passage_changed(session, result);
            }
            Ack::Search { generation, result } if generation >= palette::GENERATION_BASE => {
                self.command_bar.search.receive(generation, result)
            }
            Ack::Search { generation, result } => self.search.receive(generation, result),
            Ack::Corpus {
                question,
                result,
                stop,
            } => self.corpus_received(question, result, stop),
            Ack::Draft { note, seq, result } => {
                if result.is_ok() && self.first_save.is_none() {
                    self.first_save = Some(now);
                }
                if let Some(open) = &mut self.open
                    && open.id == note
                {
                    open.draft.acknowledge(seq, result);
                } else if let Some(editor) = self.others.get_mut(&note) {
                    if let Err(err) = &result {
                        self.errors.push(format!("{}: {err}", note.as_str()));
                    }
                    editor.draft.acknowledge(seq, result);
                }
            }
            Ack::Command {
                result: Err(err), ..
            } => self.errors.push(err),
            Ack::Export {
                note,
                revision,
                text,
                written,
            } => {
                let Some(panel) = &mut self.export else {
                    return;
                };
                if panel.note != note {
                    return;
                }
                panel.revision = revision;
                panel.message = match &written {
                    None => None,
                    Some(Ok(w)) if w.renamed => Some(tf!(
                        "Créé sous un autre nom, le nom prévu existait : {}",
                        "Created under another name, the intended one existed: {}",
                        w.path.display()
                    )),
                    Some(Ok(w)) => Some(tf!("Créé : {}", "Created: {}", w.path.display())),
                    Some(Err(err)) => Some(tf!("Échec : {err}", "Failed: {err}")),
                };
                panel.preview = Some(text);
            }
            Ack::Command { .. } => {}
            Ack::Erased {
                result: Err(err), ..
            } => self.errors.push(err),
            Ack::Erased {
                session,
                mode,
                result: Ok(removed),
            } => {
                if removed.residue {
                    self.errors.push(
                        t!("Supprimé. Un autre programme lit la base : fermez-le puis relancez Zveno pour effacer aussi son journal.", "Deleted. Another program is reading the database: close it, then restart Zveno to erase its journal too.")
                            .into(),
                    );
                }
                self.invalidate_report(&session);
                self.recovered.remove(&session);
                if self.current_session() == Some(&session) {
                    self.catch_up = Default::default();
                    self.stop_capture(false);
                    self.export = None;
                    self.reading = Default::default();
                    self.verbatim.view = Default::default();
                }
                self.search.invalidate();
                if mode == Erasure::Session {
                    for entry in self.entries.iter().filter(|e| e.session == session) {
                        self.others.remove(&entry.id);
                        if self.open.as_ref().is_some_and(|o| o.id == entry.id) {
                            self.open = None;
                        }
                        if self.export.as_ref().is_some_and(|p| p.note == entry.id) {
                            self.export = None;
                        }
                    }
                    self.entries.retain(|e| e.session != session);
                }
            }
        }
    }
}
