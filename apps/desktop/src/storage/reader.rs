//! L10 · Accès bref en lecture seule, sans le verrou du dossier : un autre processus lit pendant
//! que le carnet est ouvert. Aucune donnée n'est créée ni migrée. À ouvrir pour une demande puis à
//! fermer : une restauration exige l'accès exclusif à la base.
use super::{
    DATABASE, Filter, Hit, HitKind, Passage, SCHEMA_VERSION, StoreError, check_private,
    corpus_query, fts_query, parse, passages, preference, read_revision, search, secure_files,
};
use carnet_core::{Content, NoteId, SessionId, Stability};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::path::Path;

/// Une note et la séance dont elle garde le verbatim.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meeting {
    pub note: String,
    pub session: String,
    pub title: String,
    pub project: Option<String>,
    pub utc_ms: i64,
    pub offset_minutes: i32,
    /// Passages définitifs du verbatim.
    pub passages: u64,
}

/// Résultat de recherche rattaché à sa note.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub meeting: Meeting,
    pub hit: Hit,
    /// Début du passage trouvé dans la séance, absent pour une note.
    pub start_ms: Option<u64>,
}

pub struct Reader {
    conn: Connection,
}

const MEETING: &str =
    "SELECT n.id, n.session, r.title, r.project, n.created_utc_ms, n.offset_minutes,
        (SELECT count(DISTINCT s.id) FROM segments s
         WHERE s.session = n.session AND s.stability = 'final')
 FROM notes n JOIN revisions r ON r.note = n.id
  AND r.number = (SELECT max(number) FROM revisions WHERE note = n.id)";

fn meeting(row: &rusqlite::Row<'_>) -> rusqlite::Result<Meeting> {
    Ok(Meeting {
        note: row.get(0)?,
        session: row.get(1)?,
        title: row.get(2)?,
        project: row.get(3)?,
        utc_ms: row.get(4)?,
        offset_minutes: row.get(5)?,
        passages: row.get::<_, i64>(6)? as u64,
    })
}

impl Reader {
    /// Faux tant que Zveno n'a jamais été ouvert.
    pub fn exists(dir: &Path) -> bool {
        dir.join(DATABASE).exists()
    }

    /// Toutes les lectures de cet accès voient le même état de la base.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        check_private(dir)?;
        secure_files(dir)?;
        let conn = Connection::open_with_flags(
            dir.join(DATABASE),
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        conn.execute_batch("BEGIN")?;
        let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        match version.cmp(&SCHEMA_VERSION) {
            std::cmp::Ordering::Less => Err(StoreError::OlderSchema(version)),
            std::cmp::Ordering::Greater => Err(StoreError::NewerSchema(version)),
            std::cmp::Ordering::Equal => Ok(Self { conn }),
        }
    }

    pub fn preference(&self, key: &str) -> Result<Option<String>, StoreError> {
        preference(&self.conn, key)
    }

    /// Notes de la plus récente à la plus ancienne.
    pub fn meetings(
        &self,
        filter: &Filter,
        limit: usize,
        skip: usize,
    ) -> Result<Vec<Meeting>, StoreError> {
        let mut stmt = self.conn.prepare(&format!(
            "{MEETING}
             WHERE (?1 IS NULL OR r.project = ?1)
               AND (?2 IS NULL OR n.created_utc_ms >= ?2)
               AND (?3 IS NULL OR n.created_utc_ms <= ?3)
             ORDER BY n.created_utc_ms DESC, n.rowid DESC LIMIT ?4 OFFSET ?5"
        ))?;
        let rows = stmt.query_map(
            params![
                filter.project,
                filter.from_utc_ms,
                filter.to_utc_ms,
                limit as i64,
                skip as i64
            ],
            meeting,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn meeting(&self, note: &str) -> Result<Option<Meeting>, StoreError> {
        Ok(self
            .conn
            .query_row(&format!("{MEETING} WHERE n.id = ?1"), [note], meeting)
            .optional()?)
    }

    /// Tous les mots d'abord. Sans résultat, une question en langage courant est élargie à
    /// l'un de ses mots longs.
    pub fn search(
        &self,
        input: &str,
        filter: &Filter,
        limit: usize,
    ) -> Result<Vec<Found>, StoreError> {
        for query in [fts_query(input), corpus_query(input)]
            .into_iter()
            .flatten()
        {
            let hits = search::find(&self.conn, Some(&query), filter, limit)?;
            let mut found = Vec::with_capacity(hits.len());
            for hit in hits {
                found.extend(self.locate(hit)?);
            }
            if !found.is_empty() {
                return Ok(found);
            }
        }
        Ok(Vec::new())
    }

    /// Un passage encore provisoire, ou sans note pour l'ouvrir, est écarté.
    fn locate(&self, hit: Hit) -> Result<Option<Found>, StoreError> {
        let (note, start_ms) = match hit.kind {
            HitKind::Note => (Some(hit.reference.clone()), None),
            HitKind::Segment => {
                let start: Option<i64> = self
                    .conn
                    .query_row(
                        "SELECT start_ms FROM segments WHERE session = ?1 AND id = ?2
                         AND revision = ?3 AND stability = 'final'",
                        params![hit.session, hit.reference, hit.revision as i64],
                        |row| row.get(0),
                    )
                    .optional()?;
                if start.is_none() {
                    return Ok(None);
                }
                let note = self
                    .conn
                    .query_row(
                        "SELECT id FROM notes WHERE session = ?1 ORDER BY rowid LIMIT 1",
                        [&hit.session],
                        |row| row.get(0),
                    )
                    .optional()?;
                (note, start.map(|ms| ms as u64))
            }
        };
        let Some(note) = note else { return Ok(None) };
        Ok(self.meeting(&note)?.map(|meeting| Found {
            meeting,
            hit,
            start_ms,
        }))
    }

    /// Version courante de la note.
    pub fn content(&self, meeting: &Meeting) -> Result<Content, StoreError> {
        let number = self.conn.query_row(
            "SELECT max(number) FROM revisions WHERE note = ?1",
            [&meeting.note],
            |row| row.get(0),
        )?;
        let note = parse(NoteId::new, meeting.note.clone())?;
        Ok(read_revision(&self.conn, &note, number)?.content().clone())
    }

    /// Passages définitifs, corrections comprises, dans l'ordre de la réunion.
    pub fn transcript(&self, meeting: &Meeting) -> Result<Vec<Passage>, StoreError> {
        let session = parse(SessionId::new, meeting.session.clone())?;
        let mut passages = passages::timeline(&self.conn, &session)?;
        passages.retain(|p| {
            p.segment.stability == Stability::Final && !p.segment.text.trim().is_empty()
        });
        Ok(passages)
    }
}
