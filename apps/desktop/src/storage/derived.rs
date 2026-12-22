//! Verbatim et propositions dérivées d'une séance.

use carnet_core::synthesis::Selection;
use carnet_core::{
    BlockId, Decision, Evidence, Kind, NoteId, Proposal, ProposalId, Review, RevisionNumber,
    Segment, SegmentId, SessionId, SourceRef, Stability, Track, Transcript,
};
use rusqlite::{Connection, OptionalExtension, params};

use super::relay::Written;
use super::{Store, StoreError, corrupt, erasure, parse};
use crate::capture::journal::Entry;

enum Outcome {
    Saved,
    Erased,
    Rejected,
}

/// Refus dû au segment lui-même : le rejouer donnerait le même résultat.
fn permanent(error: &StoreError) -> bool {
    match error {
        StoreError::Corrupt(_) | StoreError::StalePassage => true,
        StoreError::Sql(error) => {
            error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation)
        }
        _ => false,
    }
}

fn insert_final(
    tx: &Connection,
    tasks: &mut super::jobs::Tasks,
    item: &crate::speech::Final,
) -> Result<(), StoreError> {
    if item.segment.stability != Stability::Final
        || item.segment.revision != RevisionNumber::FIRST
        || item.end_ms <= item.segment.start_ms
        || item.segment.text.trim().is_empty()
    {
        return Err(StoreError::Corrupt("segment de parole invalide".into()));
    }
    insert_segment(tx, tasks, &item.session, &item.segment, Some(item.end_ms))
}

fn insert_segment(
    tx: &Connection,
    tasks: &mut super::jobs::Tasks,
    session: &SessionId,
    segment: &Segment,
    end_ms: Option<u64>,
) -> Result<(), StoreError> {
    if erasure::is_erased(tx, session)? || erasure::is_purged(tx, session)? {
        return Err(StoreError::Erased);
    }
    if super::passages::removed(tx, session, &segment.id)? {
        return Err(StoreError::Erased);
    }
    let (latest, corrected): (i64, bool) = tx.query_row(
        "SELECT COALESCE(MAX(revision),0),COALESCE(MAX(corrected),0)
         FROM segments WHERE session=?1 AND id=?2",
        params![session.as_str(), segment.id.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let latest = latest as u64;
    if segment.revision.get() > latest && (corrected || segment.revision.get() != latest + 1) {
        return Err(StoreError::StalePassage);
    }
    let track = match segment.track {
        Track::Microphone => "micro",
        Track::Output => "sortie",
    };
    let stability = match segment.stability {
        Stability::Hypothesis => "hypothese",
        Stability::Final => "final",
    };
    let checked = |value: u64| {
        i64::try_from(value)
            .map_err(|_| StoreError::Corrupt("horodatage ou révision hors plage".into()))
    };
    let values = params![
        session.as_str(),
        segment.id.as_str(),
        checked(segment.revision.get())?,
        track,
        checked(segment.start_ms)?,
        stability,
        segment.text,
        end_ms.map(checked).transpose()?
    ];
    let inserted = tx.execute(
        "INSERT INTO segments (session, id, revision, track, start_ms, stability, text, end_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(session,id,revision) DO NOTHING",
        values,
    )?;
    if inserted == 0 {
        let same: bool = tx.query_row(
            "SELECT track = ?4 AND start_ms = ?5 AND stability = ?6 AND text = ?7 AND end_ms IS ?8
             FROM segments WHERE session = ?1 AND id = ?2 AND revision = ?3",
            values,
            |r| r.get(0),
        )?;
        if !same {
            return Err(StoreError::Corrupt(
                "révision du segment déjà utilisée".into(),
            ));
        }
    } else {
        if latest > 0 {
            tasks.revoke_session(session);
            super::search::index_segment(tx, session.as_str(), segment.id.as_str())?;
        } else {
            super::search::index_new_segment(tx, session.as_str(), segment.id.as_str())?;
        }
    }
    Ok(())
}

impl Store {
    /// Lit uniquement les révisions courantes sélectionnées dans une même transaction.
    /// Tout refus invalide l'ensemble, sans envoyer silencieusement une sélection réduite.
    pub(crate) fn selected_text(
        &self,
        selection: &Selection,
        local: bool,
    ) -> Result<Option<Vec<String>>, StoreError> {
        // Une confirmation de travail vérifie l'aperçu et journalise l'intention
        // dans la même transaction.
        let guard = self
            .conn
            .is_autocommit()
            .then(|| self.conn.unchecked_transaction())
            .transpose()?;
        let tx = &self.conn;
        let session = selection.session().as_str();
        let ended: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id = ?1 AND ended_utc_ms IS NOT NULL)",
            [session],
            |row| row.get(0),
        )?;
        // L03 · En pleine réunion, seul le verbatim est lisible, et seulement sur ce poste.
        let live = local
            && selection
                .entries()
                .all(|(_, s)| matches!(s, SourceRef::Segment { .. }));
        if !ended && !live {
            return Ok(None);
        }
        let mut texts = Vec::new();
        for (_, source) in selection.entries() {
            let text = match source {
                SourceRef::Block { note, block, revision } => tx.query_row(
                    "SELECT b.text FROM blocks b JOIN notes n ON n.id = b.note
                     WHERE n.session = ?1 AND b.note = ?2 AND b.id = ?3
                     AND b.revision = ?4 AND b.visibility = 'shareable'
                     AND b.revision = (SELECT MAX(number) FROM revisions WHERE note = b.note)",
                    params![session, note.as_str(), block.as_str(), i64::try_from(revision.get()).ok()],
                    |row| row.get::<_, String>(0),
                ),
                SourceRef::Segment { segment, revision } => tx.query_row(
                    "SELECT text FROM segments WHERE session = ?1 AND id = ?2
                     AND revision = ?3 AND stability = 'final'
                     AND revision = (SELECT MAX(revision) FROM segments WHERE session = ?1 AND id = ?2)",
                    params![session, segment.as_str(), i64::try_from(revision.get()).ok()],
                    |row| row.get::<_, String>(0),
                ),
            }.optional()?;
            let Some(text) = text else { return Ok(None) };
            texts.push(text);
        }
        if let Some(guard) = guard {
            guard.commit()?;
        }
        Ok(Some(texts))
    }

    /// Déclare une séance, sans effet si elle existe déjà.
    pub fn begin_session(
        &mut self,
        session: &SessionId,
        started_utc_ms: i64,
    ) -> Result<(), StoreError> {
        if erasure::is_erased(&self.conn, session)? {
            return Err(StoreError::Erased);
        }
        self.conn.execute(
            "INSERT OR IGNORE INTO sessions (id, started_utc_ms) VALUES (?1, ?2)",
            params![session.as_str(), started_utc_ms],
        )?;
        Ok(())
    }

    /// Refusé après suppression de la séance ou purge de son verbatim.
    pub fn record_segment(
        &mut self,
        session: &SessionId,
        segment: &Segment,
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        insert_segment(&tx, &mut self.tasks, session, segment, None)?;
        tx.commit()?;
        Ok(())
    }

    /// Une livraison répétée du même intervalle et du même texte est sans effet.
    /// Une identité réutilisée avec un contenu divergent ne remplace jamais la première version.
    pub fn record_final(&mut self, item: &crate::speech::Final) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        insert_final(&tx, &mut self.tasks, item)?;
        tx.commit()?;
        Ok(())
    }

    /// C12 · Un lot, une transaction. Un segment effacé ou invalide est écarté seul. Une panne
    /// annule tout le lot : rien n'est confirmé avant le commit, tout peut être rejoué.
    pub(super) fn record_voice(
        &mut self,
        items: Vec<crate::speech::Final>,
        notes: &[Entry],
    ) -> Written {
        match self.try_voice(&items, notes) {
            Ok(outcomes) => {
                let mut written = Written::default();
                for (item, outcome) in items.into_iter().zip(outcomes) {
                    match outcome {
                        Outcome::Saved => written.saved.push(item),
                        Outcome::Erased => written.erased += 1,
                        Outcome::Rejected => written.rejected += 1,
                    }
                }
                written
            }
            Err(error) => Written {
                failed: Some((error.to_string(), items)),
                ..Default::default()
            },
        }
    }

    fn try_voice(
        &mut self,
        items: &[crate::speech::Final],
        notes: &[Entry],
    ) -> Result<Vec<Outcome>, StoreError> {
        let mut tx = self.conn.transaction()?;
        let mut outcomes = Vec::with_capacity(items.len());
        for item in items {
            // Sans validation, le point de reprise est annulé à sa destruction.
            let step = tx.savepoint()?;
            outcomes.push(match insert_final(&step, &mut self.tasks, item) {
                Ok(()) => {
                    step.commit()?;
                    Outcome::Saved
                }
                Err(StoreError::Erased) => Outcome::Erased,
                Err(error) if permanent(&error) => Outcome::Rejected,
                Err(error) => return Err(error),
            });
        }
        for entry in notes {
            super::recovery::record_entry(&tx, entry)?;
        }
        tx.commit()?;
        Ok(outcomes)
    }

    pub fn load_transcript(&self, session: &SessionId) -> Result<Transcript, StoreError> {
        let mut transcript = Transcript::new(session.clone());
        let mut stmt = self.conn.prepare(
            "SELECT id, revision, track, start_ms, stability, text FROM segments
             WHERE session = ?1 ORDER BY id, revision",
        )?;
        let rows = stmt.query_map([session.as_str()], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        for row in rows {
            let (id, revision, track, start_ms, stability, text) = row?;
            transcript
                .record(Segment {
                    id: parse(SegmentId::new, id)?,
                    revision: revision_number(revision)?,
                    track: match track.as_str() {
                        "micro" => Track::Microphone,
                        _ => Track::Output,
                    },
                    start_ms: start_ms as u64,
                    stability: match stability.as_str() {
                        "final" => Stability::Final,
                        _ => Stability::Hypothesis,
                    },
                    text,
                })
                .map_err(|err| StoreError::Corrupt(format!("{err:?}")))?;
        }
        Ok(transcript)
    }

    /// Enregistre une proposition et ses extraits. Refusé si la séance est supprimée,
    /// ou si une preuve cite un verbatim déjà purgé.
    pub fn save_proposal(&mut self, proposal: &Proposal) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        Self::insert_proposal(&tx, proposal)?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn insert_proposal(
        tx: &rusqlite::Transaction,
        proposal: &Proposal,
    ) -> Result<(), StoreError> {
        let session = proposal.session();

        let cites_segment = proposal
            .evidence()
            .iter()
            .any(|e| matches!(e.source, SourceRef::Segment { .. }));
        if erasure::is_erased(tx, session)? || (cites_segment && erasure::is_purged(tx, session)?) {
            return Err(StoreError::Erased);
        }
        for evidence in proposal.evidence() {
            if let SourceRef::Segment { segment, .. } = &evidence.source
                && super::passages::removed(tx, session, segment)?
            {
                return Err(StoreError::Erased);
            }
        }
        if let Some(old) = Self::proposals(tx, session, Some(proposal.id()))?.pop() {
            if old.text() != proposal.text()
                || old.kind() != proposal.kind()
                || old.evidence() != proposal.evidence()
                || (proposal.review() != Review::Pending && old.review() != proposal.review())
            {
                return Err(StoreError::Corrupt(
                    "Identifiant de proposition déjà utilisé".into(),
                ));
            }
            return Ok(());
        }
        let (kind, owner, due) = match proposal.kind() {
            Kind::Decision => ("decision", None, None),
            Kind::OpenQuestion => ("question_ouverte", None, None),
            Kind::Action { owner, due } => ("action", owner.as_deref(), due.as_deref()),
        };
        tx.execute(
            "INSERT INTO proposals (session, id, kind, owner, due, text, review)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                session.as_str(),
                proposal.id().as_str(),
                kind,
                owner,
                due,
                proposal.text(),
                match proposal.review() {
                    Review::Pending => "attente",
                    Review::Accepted => "acceptee",
                    Review::Rejected => "rejetee",
                },
            ],
        )?;
        for (position, evidence) in proposal.evidence().iter().enumerate() {
            let (note, block, segment, revision) = match &evidence.source {
                SourceRef::Block {
                    note,
                    block,
                    revision,
                } => (Some(note.as_str()), Some(block.as_str()), None, revision),
                SourceRef::Segment { segment, revision } => {
                    (None, None, Some(segment.as_str()), revision)
                }
            };
            tx.execute(
                "INSERT INTO evidence (session, proposal, position, note, block, segment, revision, quote)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    session.as_str(),
                    proposal.id().as_str(),
                    position as i64,
                    note,
                    block,
                    segment,
                    revision.get() as i64,
                    evidence.quote,
                ],
            )?;
        }

        Ok(())
    }

    pub fn load_proposals(&self, session: &SessionId) -> Result<Vec<Proposal>, StoreError> {
        Self::proposals(&self.conn, session, None)
    }

    pub fn inspect_proposals(
        &self,
        book: &carnet_core::Notebook,
        session: &SessionId,
    ) -> Result<Vec<carnet_core::Inspection>, StoreError> {
        let transcript = self.load_transcript(session)?;
        let resolver = carnet_core::Resolver::new(book, [&transcript]);
        Ok(self
            .load_proposals(session)?
            .into_iter()
            .map(|item| resolver.inspect(item))
            .collect())
    }

    pub(super) fn proposals(
        conn: &rusqlite::Connection,
        session: &SessionId,
        id: Option<&ProposalId>,
    ) -> Result<Vec<Proposal>, StoreError> {
        let mut proposals = conn.prepare(
            "SELECT id, kind, owner, due, text, review FROM proposals WHERE session = ?1 AND (?2 IS NULL OR id=?2) ORDER BY id",
        )?;
        let mut evidence = conn.prepare(
            "SELECT note, block, segment, revision, quote FROM evidence
             WHERE session = ?1 AND proposal = ?2 ORDER BY position",
        )?;
        let rows = proposals
            .query_map(
                params![session.as_str(), id.map(ProposalId::as_str)],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(rows.len());
        for (id, kind, owner, due, text, review) in rows {
            let items = evidence
                .query_map(params![session.as_str(), id], |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })?
                .map(|row| {
                    let (note, block, segment, revision, quote) = row?;
                    let revision = revision_number(revision)?;
                    let source = match (note, block, segment) {
                        (Some(note), Some(block), None) => SourceRef::Block {
                            note: parse(NoteId::new, note)?,
                            block: parse(BlockId::new, block)?,
                            revision,
                        },
                        (None, None, Some(segment)) => SourceRef::Segment {
                            segment: parse(SegmentId::new, segment)?,
                            revision,
                        },
                        _ => return Err(StoreError::Corrupt("preuve sans source".into())),
                    };
                    Ok(Evidence { source, quote })
                })
                .collect::<Result<Vec<_>, StoreError>>()?;
            let kind = match kind.as_str() {
                "decision" => Kind::Decision,
                "question_ouverte" => Kind::OpenQuestion,
                _ => Kind::Action { owner, due },
            };
            let mut proposal = Proposal::new(
                parse(ProposalId::new, id)?,
                session.clone(),
                kind,
                text,
                items,
            )
            .map_err(|err| StoreError::Corrupt(format!("{err:?}")))?;
            let decision = match review.as_str() {
                "acceptee" => Some(Decision::Accept),
                "rejetee" => Some(Decision::Reject),
                _ => None,
            };
            if let Some(decision) = decision {
                proposal
                    .decide(decision)
                    .map_err(|err| StoreError::Corrupt(format!("{err:?}")))?;
            }
            out.push(proposal);
        }
        Ok(out)
    }
}

pub(super) fn revision_number(value: i64) -> Result<RevisionNumber, StoreError> {
    u64::try_from(value)
        .ok()
        .and_then(RevisionNumber::new)
        .ok_or_else(|| corrupt(carnet_core::NoteError::UnknownRevision))
}
