//! Inventaire par séance, purge du verbatim et suppression complète (D01, ADR 006).
//!
//! Chaque effacement est une seule transaction qui écrit aussi son point de suppression.
//! Après validation, les pages libérées sont écrasées (`secure_delete`) et le journal WAL
//! est vidé. Cela ne prouve aucun effacement physique sur le support, ni dans les copies.

use carnet_core::SessionId;
use rusqlite::{Connection, params};

use super::{Store, StoreError, parse};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Erasure {
    /// Retire le verbatim et les propositions qui le citent. Garde les notes et leurs révisions.
    Verbatim,
    /// Retire toutes les données de la séance.
    Session,
}

/// Nombre d'éléments par type pour une séance : présents, ou retirés par un effacement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    pub notes: u64,
    pub revisions: u64,
    pub blocks: u64,
    pub segments: u64,
    pub proposals: u64,
    pub evidence: u64,
    pub search_entries: u64,
    /// Effacé de la base, mais encore lisible dans son journal jusqu'à la prochaine ouverture.
    pub residue: bool,
}

impl Store {
    pub fn inventory(&self, session: &SessionId) -> Result<Inventory, StoreError> {
        let count = |sql: &str| -> Result<u64, StoreError> {
            Ok(self
                .conn
                .query_row(sql, [session.as_str()], |row| row.get::<_, i64>(0))?
                as u64)
        };
        Ok(Inventory {
            notes: count("SELECT count(*) FROM notes WHERE session = ?1")?,
            revisions: count(
                "SELECT count(*) FROM revisions WHERE note IN (SELECT id FROM notes WHERE session = ?1)",
            )?,
            blocks: count(
                "SELECT count(*) FROM blocks WHERE note IN (SELECT id FROM notes WHERE session = ?1)",
            )?,
            segments: count("SELECT count(*) FROM segments WHERE session = ?1")?,
            proposals: count("SELECT count(*) FROM proposals WHERE session = ?1")?,
            evidence: count("SELECT count(*) FROM evidence WHERE session = ?1")?,
            search_entries: count("SELECT count(*) FROM search WHERE session = ?1")?,
            residue: false,
        })
    }

    /// Ce qu'une purge du verbatim retirerait, pour prévenir de la perte des preuves.
    pub fn verbatim_impact(&self, session: &SessionId) -> Result<Inventory, StoreError> {
        let count = |sql: &str| -> Result<u64, StoreError> {
            Ok(self
                .conn
                .query_row(sql, [session.as_str()], |row| row.get::<_, i64>(0))?
                as u64)
        };
        Ok(Inventory {
            segments: count("SELECT count(*) FROM segments WHERE session = ?1")?,
            proposals: count(CITING_SEGMENTS_COUNT)?,
            search_entries: count(
                "SELECT count(*) FROM search WHERE session = ?1 AND kind = 'segment'",
            )?,
            evidence: count(
                "SELECT count(*) FROM evidence WHERE session = ?1 AND proposal IN
                 (SELECT proposal FROM evidence WHERE session = ?1 AND segment IS NOT NULL)",
            )?,
            ..Inventory::default()
        })
    }

    /// Efface et renvoie ce qui a été retiré. Rejouer un effacement déjà fait ne retire rien.
    pub fn erase(
        &mut self,
        session: &SessionId,
        mode: Erasure,
        now_utc_ms: i64,
    ) -> Result<Inventory, StoreError> {
        let mut before = match mode {
            Erasure::Verbatim => self.verbatim_impact(session)?,
            Erasure::Session => self.inventory(session)?,
        };
        self.tasks.revoke_session(session);
        let tx = self.conn.transaction()?;
        let s = session.as_str();
        tx.execute(
            "INSERT OR IGNORE INTO erasures (session, mode, requested_utc_ms) VALUES (?1, ?2, ?3)",
            params![
                s,
                match mode {
                    Erasure::Verbatim => "verbatim",
                    Erasure::Session => "seance",
                },
                now_utc_ms
            ],
        )?;
        tx.execute("DELETE FROM capture_marks WHERE session=?1", [s])?;
        tx.execute("DELETE FROM capture_events WHERE session=?1", [s])?;
        tx.execute("DELETE FROM capture_clock WHERE session=?1", [s])?;
        tx.execute("DELETE FROM synthesis_jobs WHERE session=?1", [s])?;
        tx.execute("DELETE FROM removed_segments WHERE session = ?1", [s])?;
        match mode {
            Erasure::Verbatim => {
                tx.execute(
                    "DELETE FROM proposals WHERE session = ?1 AND id IN
                     (SELECT proposal FROM evidence WHERE session = ?1 AND segment IS NOT NULL)",
                    [s],
                )?;
                tx.execute("DELETE FROM segments WHERE session = ?1", [s])?;
                super::search::unindex_session(&tx, s, false)?;
            }
            Erasure::Session => {
                for sql in [
                    "DELETE FROM proposals WHERE session = ?1",
                    "DELETE FROM segments WHERE session = ?1",
                    "DELETE FROM blocks WHERE note IN (SELECT id FROM notes WHERE session = ?1)",
                    "DELETE FROM revisions WHERE note IN (SELECT id FROM notes WHERE session = ?1)",
                    "DELETE FROM note_meetings WHERE note IN (SELECT id FROM notes WHERE session = ?1)",
                    "DELETE FROM notes WHERE session = ?1",
                    "DELETE FROM sessions WHERE id = ?1",
                ] {
                    tx.execute(sql, [s])?;
                }
                super::search::unindex_session(&tx, s, true)?;
            }
        }
        tx.commit()?;
        self.jobs.remove(session);
        self.refuse_synthesis(session);
        // Hors transaction : retire les anciennes pages du journal. Un échec ici n'annule rien,
        // mais il est signalé.
        before.residue = !super::truncate_journal(&self.conn);
        Ok(before)
    }

    /// Séances terminées avant `now - max_age` dont le verbatim n'est pas encore purgé.
    /// La durée est fournie par l'appelant : aucune valeur par défaut n'est décidée ici (Q3).
    pub fn expired_verbatim(
        &self,
        now_utc_ms: i64,
        max_age_ms: i64,
    ) -> Result<Vec<SessionId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM sessions
             WHERE ended_utc_ms IS NOT NULL AND ended_utc_ms <= ?1 - ?2
               AND id NOT IN (SELECT session FROM erasures)
               AND id IN (SELECT session FROM segments)
             ORDER BY ended_utc_ms, id",
        )?;
        let rows = stmt.query_map(params![now_utc_ms, max_age_ms], |row| {
            row.get::<_, String>(0)
        })?;
        rows.map(|id| parse(SessionId::new, id?)).collect()
    }
}

const CITING_SEGMENTS_COUNT: &str = "SELECT count(DISTINCT proposal) FROM evidence
     WHERE session = ?1 AND segment IS NOT NULL";

pub(super) fn is_erased(conn: &Connection, session: &SessionId) -> Result<bool, StoreError> {
    has_mark(conn, session, "seance")
}

pub(super) fn is_purged(conn: &Connection, session: &SessionId) -> Result<bool, StoreError> {
    has_mark(conn, session, "verbatim")
}

fn has_mark(conn: &Connection, session: &SessionId, mode: &str) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM erasures WHERE session = ?1 AND mode = ?2)",
        params![session.as_str(), mode],
        |row| row.get(0),
    )?)
}

pub(super) fn erased_sessions(conn: &Connection) -> Result<Vec<SessionId>, StoreError> {
    let mut stmt = conn.prepare("SELECT session FROM erasures WHERE mode = 'seance'")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    rows.map(|id| parse(SessionId::new, id?)).collect()
}
