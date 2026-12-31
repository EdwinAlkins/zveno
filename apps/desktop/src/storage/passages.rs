//! Les corrections sont versionnées. La suppression retire toutes les versions et les citations.
use super::{Store, StoreError, erasure, parse, search};
use rusqlite::{Connection, Transaction, params};
use zveno_core::echo::{Said, echoes};
use zveno_core::{RevisionNumber, Segment, SegmentId, SessionId, Stability, Track};

#[derive(Clone, Debug)]
pub struct Passage {
    pub segment: Segment,
    pub end_ms: Option<u64>,
    pub corrected: bool,
    /// Voix des participants reprise par le micro. Gardé en base, écarté des lectures.
    pub echo: bool,
}

impl Passage {
    /// Texte définitif et non vide, dit par la piste annoncée.
    pub fn usable(&self) -> bool {
        self.segment.stability == Stability::Final
            && !self.segment.text.trim().is_empty()
            && !self.echo
    }
}

/// Un passage corrigé à la main n'est jamais un écho.
pub(crate) fn mark_echoes(items: &mut [Passage]) {
    let said: Vec<Said> = items
        .iter()
        .map(|p| Said {
            track: p.segment.track,
            start_ms: p.segment.start_ms,
            end_ms: p.end_ms.unwrap_or(p.segment.start_ms),
            text: if p.segment.stability == Stability::Final {
                &p.segment.text
            } else {
                ""
            },
        })
        .collect();
    let found = echoes(&said);
    for (p, echo) in items.iter_mut().zip(found) {
        p.echo = echo && !p.corrected;
    }
}

#[derive(Clone, Debug)]
pub struct ChangePassage {
    pub session: SessionId,
    pub id: SegmentId,
    pub expected: RevisionNumber,
    /// Une absence indique une suppression confirmée.
    pub text: Option<String>,
}

pub(super) fn removed(
    db: &Connection,
    session: &SessionId,
    id: &SegmentId,
) -> Result<bool, StoreError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM removed_segments WHERE session=?1 AND id=?2)",
        params![session.as_str(), id.as_str()],
        |row| row.get(0),
    )?)
}

pub(super) fn remove(tx: &Transaction, session: &str, id: &str) -> Result<(), StoreError> {
    tx.execute("DELETE FROM synthesis_jobs WHERE session=?1", [session])?;
    tx.execute(
        "INSERT OR IGNORE INTO removed_segments VALUES (?1,?2)",
        [session, id],
    )?;
    tx.execute(
        "DELETE FROM proposals WHERE session=?1 AND id IN (
        SELECT proposal FROM evidence WHERE session=?1 AND segment=?2)",
        [session, id],
    )?;
    tx.execute(
        "DELETE FROM segments WHERE session=?1 AND id=?2",
        [session, id],
    )?;
    search::index_segment(tx, session, id)
}

/// Dernière version de chaque passage, dans l'ordre de la réunion.
pub(super) fn timeline(conn: &Connection, session: &SessionId) -> Result<Vec<Passage>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id,revision,track,start_ms,stability,text,end_ms,corrected FROM segments s
         WHERE session=?1 AND revision=(SELECT MAX(revision) FROM segments
             WHERE session=?1 AND id=s.id) ORDER BY start_ms,id",
    )?;
    let mut rows = stmt.query([session.as_str()])?;
    let mut items = Vec::new();
    while let Some(row) = rows.next()? {
        items.push(Passage {
            segment: Segment {
                id: parse(SegmentId::new, row.get(0)?)?,
                revision: super::derived::revision_number(row.get(1)?)?,
                track: if row.get::<_, String>(2)? == "micro" {
                    Track::Microphone
                } else {
                    Track::Output
                },
                start_ms: row.get::<_, i64>(3)? as u64,
                stability: if row.get::<_, String>(4)? == "final" {
                    Stability::Final
                } else {
                    Stability::Hypothesis
                },
                text: row.get(5)?,
            },
            end_ms: row.get::<_, Option<i64>>(6)?.map(|t| t as u64),
            corrected: row.get(7)?,
            echo: false,
        });
    }
    mark_echoes(&mut items);
    Ok(items)
}

impl Store {
    /// L01 · Passages définitifs des `minutes` dernières minutes de la séance, comptées
    /// depuis le dernier passage : `(début en ms depuis le début de la séance, texte)`.
    pub fn recent_passages(
        &self,
        session: &SessionId,
        minutes: u32,
    ) -> Result<Vec<(u64, String)>, StoreError> {
        let finals: Vec<(u64, String)> = self
            .timeline(session)?
            .into_iter()
            .filter(Passage::usable)
            .map(|p| (p.segment.start_ms, p.segment.text))
            .collect();
        let last = finals.iter().map(|(start, _)| *start).max().unwrap_or(0);
        let from = last.saturating_sub(u64::from(minutes) * 60_000);
        Ok(finals
            .into_iter()
            .filter(|(start, _)| *start >= from)
            .collect())
    }

    pub fn timeline(&self, session: &SessionId) -> Result<Vec<Passage>, StoreError> {
        timeline(&self.conn, session)
    }

    pub fn change_passage(&mut self, change: &ChangePassage) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        let session = &change.session;
        if erasure::is_erased(&tx, session)? || erasure::is_purged(&tx, session)? {
            return Err(StoreError::Erased);
        }
        let (s, id) = (session.as_str(), change.id.as_str());
        let current: Option<i64> = tx.query_row(
            "SELECT MAX(revision) FROM segments WHERE session=?1 AND id=?2",
            [s, id],
            |row| row.get(0),
        )?;
        if current.map(super::derived::revision_number).transpose()? != Some(change.expected) {
            return Err(StoreError::StalePassage);
        }
        self.tasks.revoke_session(session);
        if let Some(text) = &change.text {
            if text.trim().is_empty() {
                return Err(StoreError::StalePassage);
            }
            tx.execute(
                "INSERT INTO segments (session,id,revision,track,start_ms,stability,text,end_ms,corrected)
                 SELECT session,id,revision+1,track,start_ms,'final',?3,end_ms,1
                 FROM segments WHERE session=?1 AND id=?2 ORDER BY revision DESC LIMIT 1",
                params![s,id,text])?;
            search::index_segment(&tx, s, id)?;
        } else {
            remove(&tx, s, id)?;
        }
        tx.commit()?;
        if change.text.is_none() {
            self.jobs.remove(session);
            self.refuse_synthesis(session);
            super::truncate_journal(&self.conn);
        }
        Ok(())
    }
}
