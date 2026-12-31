//! L'écrivain possède la génération et le résultat. La vue choisit seulement quand
//! intégrer le bloc privé à une révision, ou comparer les deux versions.
use super::{Store, StoreError, corrupt, parse};
use crate::inference::{LocalTransport, Progress, report};
pub use zveno_application::InsertedReport;
use zveno_application::{self as service, Insert, Prepare, Ready, Repository};
use zveno_core::report::{AUTHOR, ambiguous, generated};
use zveno_core::{NoteId, Notebook, Pending, RevisionNumber, Segment, SessionId, Track};
#[derive(Debug)]
pub enum ReportError {
    Service(service::Error<StoreError>),
    Worker,
    Engine(crate::inference::TransportError),
}

impl ReportError {
    /// Code pour le journal.
    pub fn code(&self) -> &'static str {
        use crate::inference::TransportError;
        match self {
            Self::Service(service::Error::Storage(e)) => e.code(),
            Self::Service(_) => "refuse_par_les_regles",
            Self::Worker => "travail_interrompu",
            Self::Engine(TransportError::Interrupted) => "annule",
            Self::Engine(TransportError::Engine) => "moteur",
            Self::Engine(TransportError::InvalidResponse) => "reponse_invalide",
            Self::Engine(_) => "autre",
        }
    }
}

impl From<StoreError> for ReportError {
    fn from(error: StoreError) -> Self {
        Self::Service(service::Error::Storage(error))
    }
}
impl From<service::Error<StoreError>> for ReportError {
    fn from(error: service::Error<StoreError>) -> Self {
        Self::Service(error)
    }
}

use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use std::thread::JoinHandle;

#[derive(Debug)]
pub enum ReportState {
    Running(Progress),
    Ready {
        generation: String,
        base: RevisionNumber,
        text: String,
        compare: bool,
        lines: Vec<ReportLine>,
    },
    Interrupted,
    Removed,
}
pub(super) struct Work {
    generation: String,
    progress: Progress,
    worker: JoinHandle<Result<zveno_core::report::Document, crate::inference::TransportError>>,
}

/// Ce que l'annulation d'écho a laissé passer jusqu'au texte. Des nombres, aucune parole.
fn log_echoes(passages: &[super::Passage]) {
    let count = |track| passages.iter().filter(|p| p.segment.track == track).count();
    let echoes = || passages.iter().filter(|p| p.echo);
    let mut fields = vec![
        ("passages_micro", count(Track::Microphone).into()),
        ("passages_sortie", count(Track::Output).into()),
        ("echos_masques", echoes().count().into()),
    ];
    if let (Some(first), Some(last)) = (echoes().next(), echoes().next_back()) {
        fields.push(("premier_ms", first.segment.start_ms.into()));
        fields.push(("dernier_ms", last.segment.start_ms.into()));
    }
    crate::log::info("echo.textes", &fields);
}

impl Store {
    pub(crate) fn report_states(
        &self,
        book: &Notebook,
    ) -> Result<Vec<(NoteId, ReportState)>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT note FROM report_jobs")?;
        stmt.query_map([], |r| r.get::<_, String>(0))?
            .map(|row| {
                let note = parse(NoteId::new, row?)?;
                let state = self.report_state(book, &note)?;
                Ok((note, state))
            })
            .collect()
    }

    fn report_state(&self, book: &Notebook, note: &NoteId) -> Result<ReportState, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT generation,base,result FROM report_jobs WHERE note=?1",
                [note.as_str()],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((generation, number, result)) = row else {
            return Ok(ReportState::Removed);
        };
        let Some(text) = result else {
            return Ok(ReportState::Interrupted);
        };
        let base = super::derived::revision_number(number)?;
        let current = book.current(note).map_err(corrupt)?;
        // L’utilisateur a pu retirer aussi le titre et la mention « À relire ».
        let edited = !generated(current)
            && self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM revisions WHERE note=?1 AND author=?2)",
                params![note.as_str(), AUTHOR],
                |r| r.get::<_, bool>(0),
            )?;
        let lines = self.report_lines(
            book.session(note).map_err(corrupt)?,
            &generation,
            &text,
            true,
        )?;
        Ok(ReportState::Ready {
            lines,
            generation,
            base,
            text,
            compare: edited || base != current.number() || ambiguous(current),
        })
    }

    pub(super) fn start_report(
        &mut self,
        book: &Notebook,
        session: &SessionId,
        note: &NoteId,
        local: Arc<LocalTransport>,
    ) -> Result<ReportState, ReportError> {
        if self.reports.contains_key(note) {
            return Err(service::Error::Stale.into());
        }
        let timeline = self.timeline(session)?;
        log_echoes(&timeline);
        let sources = timeline
            .into_iter()
            .filter(|p| !p.echo)
            .map(|p| p.segment)
            .collect();
        // Notes au moment de la fin de réunion : lues par le moteur de cet ordinateur seulement.
        let blocks = &book.current(note).map_err(corrupt)?.content().blocks;
        let notes = service::notes::lines(blocks.iter().map(|b| b.text.as_str()));
        let service::Job {
            generation,
            sources: passages,
        } = service::prepare(self, book, Prepare { session, note }, sources)?;
        let incidents = self.incidents(session).map_err(ReportError::from)?;
        let progress = Progress {
            stop: self.tasks.read(vec![session.as_str().into()], false),
            ..Default::default()
        };

        let engine = local.scoped(progress.stop.clone()).in_background();
        let counter = progress.clone();
        let lang = zveno_i18n::lang::lang();
        // Les passages sont placés depuis le début de la séance, reprises comprises.
        let heard = passages.last().map_or(0, |p| p.start_ms as i64);
        let started: i64 = self
            .conn
            .query_row(
                "SELECT started_utc_ms FROM sessions WHERE id=?1",
                [session.as_str()],
                |r| r.get(0),
            )
            .map_err(StoreError::from)?;
        let offset = i64::from(book.date(note).map_err(corrupt)?.offset_minutes()) * 60_000;
        let day = (started + heard + offset).div_euclid(86_400_000);
        let stamps = self.preference(report::STAMPS_KEY)?.as_deref() == Some("oui");
        let write = move || {
            report::write_report(&engine, &notes, &passages, stamps, day, &|done, total| {
                if done == 0 {
                    counter.start(total)
                } else {
                    counter.step()
                }
            })
            .map(|mut doc| {
                crate::capture::journal::annotate(&mut doc.text, &incidents);
                doc
            })
        };
        let worker = std::thread::Builder::new()
            .name("compte-rendu".into())
            .spawn(move || zveno_i18n::lang::with(lang, write))
            .map_err(|e| {
                let _ = self.interrupt_report(&generation);
                ReportError::from(StoreError::Io(e))
            })?;
        self.reports.insert(
            note.clone(),
            Work {
                generation,
                progress: progress.clone(),
                worker,
            },
        );
        Ok(ReportState::Running(progress))
    }

    fn interrupt_report(&self, id: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE report_jobs SET state='interrupted' WHERE generation=?1 AND state='running'",
            [id],
        )?;
        Ok(())
    }

    pub(super) fn finish_reports(
        &mut self,
        book: &Notebook,
    ) -> Vec<(NoteId, Result<ReportState, ReportError>)> {
        let done: Vec<_> = self
            .reports
            .iter()
            .filter(|(_, job)| job.worker.is_finished())
            .map(|(note, _)| note.clone())
            .collect();
        done.into_iter()
            .map(|note| {
                let job = self.reports.remove(&note).unwrap();
                let state = self.save_result(book, &note, job);
                (note, state)
            })
            .collect()
    }

    fn save_result(
        &self,
        book: &Notebook,
        note: &NoteId,
        job: Work,
    ) -> Result<ReportState, ReportError> {
        let result = job
            .worker
            .join()
            .map_err(|_| ReportError::Worker)
            .and_then(|r| r.map_err(ReportError::Engine));
        let text = result
            .as_ref()
            .ok()
            .filter(|_| !job.progress.stop.cancelled());
        let saved = (|| -> Result<usize, StoreError> {
            let tx = self.conn.unchecked_transaction()?;
            let n=tx.execute(
                "UPDATE report_jobs SET state=CASE WHEN ?2 IS NULL THEN 'interrupted' ELSE 'ready' END,
                 result=?2 WHERE generation=?1 AND state='running'",
                params![job.generation, text.map(|doc|doc.text.as_str())],
            )?;
            if n == 1
                && let Some(doc) = text
            {
                let mut stmt=tx.prepare(
                    "INSERT INTO report_links(pending,first_byte,last_byte,session,segment,revision)
                     SELECT ?1,?2,?3,j.session,r.segment,r.revision FROM report_sources r
                     JOIN report_jobs j ON j.generation=r.generation
                     WHERE r.generation=?1 AND r.segment=?4 AND r.revision=?5")?;
                for link in &doc.links {
                    for citation in &link.evidence {
                        if stmt.execute(params![
                            job.generation,
                            link.range.start as i64,
                            link.range.end as i64,
                            citation.segment.as_str(),
                            citation.revision.get() as i64
                        ])? != 1
                        {
                            return Err(StoreError::StaleReview);
                        }
                    }
                }
            }
            tx.commit()?;
            Ok(n)
        })();
        match saved {
            Ok(n) => {
                if n != 0 && !job.progress.stop.cancelled() {
                    result?;
                }
                Ok(self.report_state(book, note)?)
            }
            Err(err) => {
                let _ = self.interrupt_report(&job.generation);
                Err(err.into())
            }
        }
    }

    pub(super) fn stop_reports(&mut self) {
        for (_, job) in std::mem::take(&mut self.reports) {
            job.progress.stop.cancel();
            let _ = self.interrupt_report(&job.generation);
            let _ = job.worker.join();
        }
    }

    pub(super) fn insert_report(
        &mut self,
        book: &mut Notebook,
        note: &NoteId,
        generation: &str,
        expected: RevisionNumber,
        append: bool,
    ) -> Result<InsertedReport, ReportError> {
        let ReportState::Ready {
            generation: id,
            text,
            base,
            compare,
            ..
        } = self.report_state(book, note)?
        else {
            return Err(service::Error::Stale.into());
        };
        Ok(service::insert(
            self,
            book,
            Insert {
                note,
                generation,
                expected,
                append,
            },
            Ready {
                generation: id,
                base,
                text,
                compare,
            },
        )?)
    }
}

impl Repository for Store {
    type Error = StoreError;
    fn reserve(
        &mut self,
        command: &Prepare<'_>,
        base: RevisionNumber,
        passages: &[Segment],
    ) -> Result<String, StoreError> {
        let Prepare { note, session } = command;
        let tx = self.conn.transaction()?;
        tx.execute(
            "DELETE FROM report_jobs WHERE note=?1 AND state='interrupted'",
            [note.as_str()],
        )?;
        let generation: String = tx.query_row(
            "INSERT INTO report_jobs(note,session,generation,base,state)
                SELECT ?1,?2,'rapport-'||lower(hex(randomblob(16))),?3,'running'
                WHERE EXISTS(SELECT 1 FROM sessions WHERE id=?2 AND ended_utc_ms IS NOT NULL)
                RETURNING generation",
            params![note.as_str(), session.as_str(), base.get() as i64],
            |r| r.get(0),
        )?;
        {
            let mut stmt = tx.prepare("INSERT INTO report_sources VALUES(?1,?2,?3)")?;
            for s in passages {
                stmt.execute(params![generation, s.id.as_str(), s.revision.get() as i64])?;
            }
        }
        tx.commit()?;
        Ok(generation)
    }
    fn commit(&mut self, pending: &Pending, generation: &str) -> Result<(), StoreError> {
        self.write_revision(pending, Some(generation))
    }
}

#[derive(Debug)]
pub struct ReportLine {
    pub label: String,
    pub proofs: Vec<ReportProof>,
}
#[derive(Debug)]
pub struct ReportProof {
    pub citation: zveno_core::report::Citation,
    pub end_ms: Option<u64>,
    pub current: bool,
}

/// E03 · Passages d'où vient une ligne de compte rendu, dans leur version actuelle.
#[derive(Clone, Debug)]
pub struct ActionSource {
    /// Texte de la ligne quand le compte rendu a été écrit.
    pub label: String,
    pub passages: Vec<Segment>,
}

impl Store {
    /// Sources de tous les comptes rendus de la note. La note a pu changer depuis : les liens
    /// tiennent à la révision qui les a écrits, pas à la version affichée.
    pub(super) fn action_sources(&self, note: &NoteId) -> Result<Vec<ActionSource>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT b.text,l.first_byte,l.last_byte,s.id,s.revision,s.track,s.start_ms,s.text
             FROM revisions r
             JOIN report_links l ON l.published=r.command
             JOIN blocks b ON b.note=r.note AND b.revision=r.number AND b.id=r.command
             JOIN segments s ON s.session=l.session AND s.id=l.segment
              AND s.revision=(SELECT max(revision) FROM segments
                              WHERE session=l.session AND id=l.segment)
             WHERE r.note=?1 AND s.stability='final'
             ORDER BY r.number DESC,l.first_byte,s.start_ms,s.id",
        )?;
        let mut rows = stmt.query([note.as_str()])?;
        let mut sources: Vec<ActionSource> = Vec::new();
        while let Some(row) = rows.next()? {
            let offset = |i: usize| -> Result<usize, StoreError> {
                usize::try_from(row.get::<_, i64>(i)?).map_err(|_| StoreError::StaleReview)
            };
            let text = row.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?;
            let label = text
                .get(offset(1)?..offset(2)?)
                .ok_or(StoreError::StaleReview)?;
            // Avant E03, le lien couvrait aussi la ligne « Responsable ».
            let label = label.lines().next().unwrap_or_default();
            let passage = Segment {
                id: parse(zveno_core::SegmentId::new, row.get(3)?)?,
                revision: super::derived::revision_number(row.get(4)?)?,
                track: if row.get::<_, String>(5)? == "micro" {
                    zveno_core::Track::Microphone
                } else {
                    zveno_core::Track::Output
                },
                start_ms: row.get::<_, i64>(6)? as u64,
                stability: zveno_core::Stability::Final,
                text: row.get(7)?,
            };
            match sources.last_mut().filter(|s| s.label == label) {
                Some(source) => source.passages.push(passage),
                None => sources.push(ActionSource {
                    label: label.to_owned(),
                    passages: vec![passage],
                }),
            }
        }
        Ok(sources)
    }

    /// La preuve s'ouvre uniquement sur la version citée. Une correction rend
    /// cette référence obsolète, une suppression la retire par clé étrangère.
    pub(super) fn report_lines(
        &self,
        session: &SessionId,
        generation: &str,
        text: &str,
        pending: bool,
    ) -> Result<Vec<ReportLine>, StoreError> {
        let mut stmt=self.conn.prepare(
            "SELECT l.first_byte,l.last_byte,l.segment,l.revision,s.start_ms,s.end_ms,
                    NOT EXISTS(SELECT 1 FROM segments newer WHERE newer.session=l.session
                         AND newer.id=l.segment AND newer.revision>l.revision)
             FROM report_links l JOIN segments s ON s.session=l.session AND s.id=l.segment AND s.revision=l.revision
             WHERE l.session=?1 AND (l.pending=?2 OR l.published=?3) AND s.stability='final'
             ORDER BY l.first_byte,s.start_ms,l.segment")?;
        let mut rows = stmt.query(params![
            session.as_str(),
            pending.then_some(generation),
            (!pending).then_some(generation)
        ])?;
        let mut lines: Vec<ReportLine> = vec![];
        let mut previous = None;
        while let Some(row) = rows.next()? {
            let offset = |i: usize| {
                usize::try_from(row.get::<_, i64>(i)?).map_err(|_| StoreError::StaleReview)
            };
            let bounds = (offset(0)?, offset(1)?);
            if previous != Some(bounds) {
                let label = text
                    .get(bounds.0..bounds.1)
                    .ok_or(StoreError::StaleReview)?;
                lines.push(ReportLine {
                    label: label.into(),
                    proofs: vec![],
                });
                previous = Some(bounds);
            }
            let proof = ReportProof {
                citation: zveno_core::report::Citation {
                    segment: parse(zveno_core::SegmentId::new, row.get(2)?)?,
                    revision: super::derived::revision_number(row.get(3)?)?,
                    start_ms: u64::try_from(row.get::<_, i64>(4)?)
                        .map_err(|_| StoreError::StaleReview)?,
                },
                end_ms: row
                    .get::<_, Option<i64>>(5)?
                    .map(u64::try_from)
                    .transpose()
                    .map_err(|_| StoreError::StaleReview)?,
                current: row.get(6)?,
            };
            lines
                .last_mut()
                .ok_or(StoreError::StaleReview)?
                .proofs
                .push(proof);
        }
        Ok(lines)
    }
}
