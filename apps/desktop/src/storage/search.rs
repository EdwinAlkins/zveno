//! Recherche locale (D02) : FTS5 sur les titres, les notes et les segments présents.
//!
//! L'index est mis à jour dans la transaction de chaque écriture, correction ou effacement :
//! un résultat ne peut pas survivre à la donnée qu'il désigne.

use rusqlite::{Connection, OptionalExtension, params};

use super::{Store, StoreError};

/// Filtres facultatifs. Les dates sont en millisecondes UTC, bornes incluses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filter {
    pub project: Option<String>,
    pub from_utc_ms: Option<i64>,
    pub to_utc_ms: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitKind {
    Note,
    Segment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub kind: HitKind,
    /// Identifiant de la note, ou du segment dans sa séance.
    pub reference: String,
    pub session: String,
    pub project: String,
    pub utc_ms: i64,
    /// Révision indexée : toujours la révision courante.
    pub revision: u64,
    pub title: String,
    /// Extrait avec les termes trouvés entre crochets.
    pub snippet: String,
    /// Pour la lecture du segment trouvé, dans la même révision que l'extrait.
    pub segment_text: Option<String>,
    /// L07 · Piste du segment trouvé : « micro » (moi) ou « sortie » (participants).
    pub track: Option<String>,
}

/// Requête FTS5 sûre : chaque mot devient une phrase entre guillemets, le dernier en préfixe.
/// Aucun opérateur de l'utilisateur n'est interprété. `None` si rien n'est cherchable.
pub fn fts_query(input: &str) -> Option<String> {
    let words: Vec<String> = input
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{}\"", w.replace('"', "")))
        .collect();
    if words.is_empty() {
        return None;
    }
    Some(format!("{}*", words.join(" ")))
}

/// L06 · Passage de verbatim retenu pour une question sur toutes les réunions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CorpusPassage {
    pub session: String,
    pub reference: String,
    /// Titre de la note de la séance, vide si la séance n'en a pas.
    pub title: String,
    pub utc_ms: i64,
    pub text: String,
}

/// Requête large pour une question en langage courant : mots d'au moins 4 lettres, reliés
/// par OR, chacun entre guillemets. Les mots-outils courts ne restreignent rien.
pub fn corpus_query(question: &str) -> Option<String> {
    let words: Vec<String> = question
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 4)
        .map(|w| format!("\"{}\"", w.to_lowercase()))
        .collect();
    (!words.is_empty()).then(|| words.join(" OR "))
}

pub(super) fn index_note(conn: &Connection, note: &str) -> Result<(), StoreError> {
    let entry: Option<i64> = conn
        .query_row(
            "SELECT entry FROM search_notes WHERE note = ?1",
            [note],
            |row| row.get(0),
        )
        .optional()?;
    // Une note sans entrée connue est nouvelle.
    if let Some(entry) = entry {
        conn.execute(
            "DELETE FROM search WHERE rowid = ?1 AND kind = 'note' AND ref = ?2",
            params![entry, note],
        )?;
    }
    conn.execute(
        "INSERT INTO search (title, body, kind, ref, session, project, utc_ms, revision)
         SELECT r.title,
                COALESCE((SELECT group_concat(b.text, char(10) ORDER BY b.position)
                          FROM blocks b WHERE b.note = n.id AND b.revision = r.number), ''),
                'note', n.id, n.session, COALESCE(r.project, ''), n.created_utc_ms, r.number
         FROM notes n JOIN revisions r ON r.note = n.id
         WHERE n.id = ?1 AND r.number = (SELECT max(number) FROM revisions WHERE note = n.id)",
        [note],
    )?;
    conn.execute(
        "INSERT INTO search_notes VALUES (?1, last_insert_rowid())
         ON CONFLICT(note) DO UPDATE SET entry = excluded.entry",
        [note],
    )?;
    Ok(())
}

pub(super) fn index_segment(
    conn: &Connection,
    session: &str,
    segment: &str,
) -> Result<(), StoreError> {
    let entry: Option<i64> = conn
        .query_row(
            "DELETE FROM search_segments WHERE session = ?1 AND segment = ?2 RETURNING entry",
            params![session, segment],
            |row| row.get(0),
        )
        .optional()?;
    let removed = match entry {
        Some(entry) => conn.execute(
            "DELETE FROM search WHERE rowid = ?1 AND kind = 'segment' AND session = ?2 AND ref = ?3",
            params![entry, session, segment],
        )?,
        None => 0,
    };
    // Entrée inconnue : parcourir tout l'index plutôt que d'y laisser un texte supprimé.
    if removed == 0 {
        conn.execute(
            "DELETE FROM search WHERE kind = 'segment' AND session = ?1 AND ref = ?2",
            params![session, segment],
        )?;
    }
    index_new_segment(conn, session, segment)
}

/// Premier passage sous cet identifiant : rien à retirer.
pub(super) fn index_new_segment(
    conn: &Connection,
    session: &str,
    segment: &str,
) -> Result<(), StoreError> {
    let inserted = conn.execute(
        "INSERT INTO search (title, body, kind, ref, session, project, utc_ms, revision)
         SELECT '', s.text, 'segment', s.id, s.session, '', se.started_utc_ms + s.start_ms,
                s.revision
         FROM segments s JOIN sessions se ON se.id = s.session
         WHERE s.session = ?1 AND s.id = ?2
           AND s.revision = (SELECT max(revision) FROM segments WHERE session = ?1 AND id = ?2)",
        params![session, segment],
    )?;
    if inserted > 0 {
        conn.execute(
            "INSERT INTO search_segments VALUES (?1, ?2, last_insert_rowid())
             ON CONFLICT(session, segment) DO UPDATE SET entry = excluded.entry",
            params![session, segment],
        )?;
    }
    Ok(())
}

/// Retire de l'index les segments d'une séance, et aussi ses notes si `notes`. Parcourt tout
/// l'index : un effacement est rare et ne doit rien laisser.
pub(super) fn unindex_session(
    conn: &Connection,
    session: &str,
    notes: bool,
) -> Result<(), StoreError> {
    conn.execute(
        "DELETE FROM search WHERE session = ?1 AND (kind = 'segment' OR ?2)",
        params![session, notes],
    )?;
    conn.execute("DELETE FROM search_segments WHERE session = ?1", [session])?;
    Ok(())
}

/// Exécute une requête FTS5 déjà préparée, ou parcourt par date sans requête. Partagée par le
/// carnet ouvert et l'accès en lecture seule (L10).
pub(super) fn find(
    conn: &Connection,
    query: Option<&str>,
    filter: &Filter,
    limit: usize,
) -> Result<Vec<Hit>, StoreError> {
    let (excerpt, condition, order) = match query {
        Some(_) => (
            "snippet(search, -1, '[', ']', '…', 12)",
            "search MATCH ?1",
            "bm25(search, 10.0, 1.0)",
        ),
        None => ("substr(body, 1, 100)", "?1 IS NULL", "utc_ms DESC"),
    };
    // Seuls les fragments SQL constants ci-dessus varient. Toutes les saisies sont liées.
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT kind, ref, session,
                CASE WHEN kind = 'segment' THEN coalesce(?2, '') ELSE project END,
                utc_ms, revision, title, {excerpt},
                CASE WHEN kind = 'segment' THEN body END,
                CASE WHEN kind = 'segment' THEN
                    (SELECT track FROM segments g WHERE g.session = search.session
                     AND g.id = search.ref ORDER BY g.revision DESC LIMIT 1) END
         FROM search
         WHERE {condition}
           AND (?2 IS NULL OR (kind = 'note' AND project = ?2)
                OR (kind = 'segment' AND session IN
                    (SELECT session FROM search WHERE kind = 'note' AND project = ?2)))
           AND (?3 IS NULL OR utc_ms >= ?3)
           AND (?4 IS NULL OR utc_ms <= ?4)
         ORDER BY {order}, session, ref
         LIMIT ?5",
    ))?;
    let rows = stmt.query_map(
        params![
            query,
            filter.project,
            filter.from_utc_ms,
            filter.to_utc_ms,
            limit as i64
        ],
        |row| {
            Ok(Hit {
                kind: if row.get::<_, String>(0)? == "note" {
                    HitKind::Note
                } else {
                    HitKind::Segment
                },
                reference: row.get(1)?,
                session: row.get(2)?,
                project: row.get(3)?,
                utc_ms: row.get(4)?,
                revision: row.get::<_, i64>(5)? as u64,
                title: row.get(6)?,
                snippet: row.get(7)?,
                segment_text: row.get(8)?,
                track: row.get(9)?,
            })
        },
    )?;
    Ok(rows.collect::<Result<_, _>>()?)
}

impl Store {
    /// Recherche classée par pertinence (titre pondéré), ou par date si seuls les filtres
    /// sont renseignés. Un segment appartient aux projets actuels des notes de sa séance.
    pub fn search(
        &self,
        input: &str,
        filter: &Filter,
        limit: usize,
    ) -> Result<Vec<Hit>, StoreError> {
        let query = fts_query(input);
        let browse = input.trim().is_empty() && filter != &Filter::default();
        if query.is_none() && !browse {
            return Ok(Vec::new());
        }
        find(&self.conn, query.as_deref(), filter, limit)
    }

    /// Reconstruit l'index depuis les tables, par exemple après une restauration.
    pub fn rebuild_search_index(&mut self) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM search", [])?;
        tx.execute("DELETE FROM search_segments", [])?;
        let notes: Vec<String> = tx
            .prepare("SELECT id FROM notes")?
            .query_map([], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        for note in &notes {
            index_note(&tx, note)?;
        }
        let segments: Vec<(String, String)> = tx
            .prepare("SELECT DISTINCT session, id FROM segments")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (session, id) in &segments {
            index_new_segment(&tx, session, id)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Nombre d'entrées de l'index, pour les contrôles.
    /// L06 · Passages de verbatim (jamais les blocs de note) les plus proches de la question.
    pub fn corpus_passages(
        &self,
        question: &str,
        limit: usize,
    ) -> Result<Vec<CorpusPassage>, StoreError> {
        let Some(query) = corpus_query(question) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare_cached(
            "SELECT session, ref,
                    coalesce((SELECT n.title FROM search n WHERE n.kind = 'note'
                              AND n.session = search.session LIMIT 1), ''),
                    utc_ms, body
             FROM search
             WHERE search MATCH ?1 AND kind = 'segment'
             ORDER BY bm25(search, 10.0, 1.0), session, ref
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![query, limit as i64], |row| {
            Ok(CorpusPassage {
                session: row.get(0)?,
                reference: row.get(1)?,
                title: row.get(2)?,
                utc_ms: row.get(3)?,
                text: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn search_index_len(&self) -> Result<u64, StoreError> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM search", [], |row| row.get(0))?;
        Ok(n as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::fts_query;

    #[test]
    fn user_operators_are_never_interpreted() {
        assert_eq!(fts_query("PDF-123"), Some("\"PDF-123\"*".into()));
        assert_eq!(
            fts_query("budget OR \"x\" NEAR(a"),
            Some("\"budget\" \"OR\" \"x\" \"NEAR(a\"*".into())
        );
        assert_eq!(fts_query("  # -- "), None);
    }
}
