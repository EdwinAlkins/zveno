//! L'état de capture est distinct de la présence d'une note manuelle non terminée.
//! Aucune estimation de durée perdue n'est enregistrée.
use super::{Store, StoreError, erasure, parse};
use crate::capture::journal::{Entry, Incident, Kind};
use carnet_core::{SessionId, Track};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeMap;

#[derive(Default, Debug, PartialEq, Eq)]
pub struct Recovery {
    /// Micro puis sortie. Un segment corrigé ne compte qu'une fois.
    pub confirmed: [u64; 2],
    pub last_end_ms: [Option<u64>; 2],
}

/// Dernier repère écrit : fin d'un passage ou d'un incident.
fn last_known(tx: &Connection, session: &SessionId) -> Result<Option<i64>, StoreError> {
    Ok(tx.query_row(
        "SELECT max(at) FROM (
            SELECT max(coalesce(end_ms,start_ms)) AS at FROM segments WHERE session=?1
            UNION ALL
            SELECT max(coalesce(end_ms,start_ms)) FROM capture_events WHERE session=?1)",
        [session.as_str()],
        |row| row.get(0),
    )?)
}

fn advance_clock(tx: &Connection, session: &SessionId, now_utc_ms: i64) -> Result<u64, StoreError> {
    let s = session.as_str();
    let origin: Option<i64> = tx
        .query_row(
            "SELECT origin_utc_ms FROM capture_clock WHERE session=?1",
            [s],
            |row| row.get(0),
        )
        .optional()?;
    let position = match last_known(tx, session)? {
        // Rien n'a encore été capté : le début de la séance est maintenant.
        None => 0,
        Some(last) => {
            // Avant C13, seule la création de la séance donne un ordre de grandeur.
            let start = match origin {
                Some(origin) => origin,
                None => tx.query_row(
                    "SELECT started_utc_ms FROM sessions WHERE id=?1",
                    [s],
                    |row| row.get(0),
                )?,
            };
            let open: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM capture_events
                 WHERE session=?1 AND track='' AND end_ms IS NULL)",
                [s],
                |row| row.get(0),
            )?;
            if !open {
                let kind = if origin.is_some() {
                    Kind::Unexpected
                } else {
                    Kind::Stop
                };
                let incident = Incident {
                    kind,
                    track: None,
                    start_ms: last as u64,
                    end_ms: None,
                    cause: String::new(),
                };
                record_entry(tx, &Entry::Incident(session.clone(), incident))?;
            }
            // Une horloge système reculée ne doit jamais recouvrir d'anciens passages.
            now_utc_ms.saturating_sub(start).max(last)
        }
    };
    tx.execute(
        "INSERT INTO capture_clock VALUES(?1,?2)
         ON CONFLICT(session) DO UPDATE SET origin_utc_ms=excluded.origin_utc_ms",
        params![s, now_utc_ms.saturating_sub(position)],
    )?;
    Ok(position as u64)
}

/// Rejouer la même écriture est sans effet. Une séance effacée ou purgée n'en garde aucune.
pub(super) fn record_entry(tx: &Connection, entry: &Entry) -> Result<(), StoreError> {
    let (Entry::Incident(session, _) | Entry::Resumed(session, _)) = entry;
    if erasure::is_erased(tx, session)? || erasure::is_purged(tx, session)? {
        return Ok(());
    }
    match entry {
        Entry::Incident(session, incident) => tx.execute(
            "INSERT INTO capture_events SELECT ?1,?2,?3,?4,?5,?6
             WHERE EXISTS(SELECT 1 FROM sessions WHERE id=?1)
             ON CONFLICT DO NOTHING",
            params![
                session.as_str(),
                incident.start_ms as i64,
                incident.kind.code(),
                match incident.track {
                    None => "",
                    Some(Track::Microphone) => "micro",
                    Some(Track::Output) => "sortie",
                },
                incident.end_ms.map(|t| t as i64),
                incident.cause
            ],
        )?,
        Entry::Resumed(session, at) => tx.execute(
            "UPDATE capture_events SET end_ms=?2
             WHERE session=?1 AND end_ms IS NULL AND start_ms<=?2",
            params![session.as_str(), *at as i64],
        )?,
    };
    Ok(())
}

impl Store {
    pub fn reopen_session(&mut self, session: &SessionId) -> Result<u64, StoreError> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        self.resume_session(session, now)
    }

    /// Rend la position, en ms, où commence le prochain enregistrement de la séance. Les
    /// nouveaux passages suivent les anciens, avec le temps réel écoulé entre les deux.
    pub fn resume_session(
        &mut self,
        session: &SessionId,
        now_utc_ms: i64,
    ) -> Result<u64, StoreError> {
        self.tasks.revoke_session(session);
        let tx = self.conn.transaction()?;
        if erasure::is_purged(&tx, session)?
            || tx.execute(
                "UPDATE sessions SET ended_utc_ms=NULL WHERE id=?1",
                [session.as_str()],
            )? != 1
        {
            return Err(StoreError::Erased);
        }
        tx.execute(
            "INSERT OR IGNORE INTO capture_marks VALUES(?1,0)",
            [session.as_str()],
        )?;
        let position = advance_clock(&tx, session, now_utc_ms)?;
        tx.commit()?;
        Ok(position)
    }

    /// Incidents de capture de la séance, dans l'ordre.
    pub fn incidents(&self, session: &SessionId) -> Result<Vec<Incident>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT kind,track,start_ms,end_ms,cause FROM capture_events
             WHERE session=?1 ORDER BY start_ms,kind,track",
        )?;
        let mut rows = stmt.query([session.as_str()])?;
        let mut items = Vec::new();
        while let Some(row) = rows.next()? {
            let code: String = row.get(0)?;
            items.push(Incident {
                kind: Kind::parse(&code)
                    .ok_or_else(|| StoreError::Corrupt(format!("incident inconnu : {code}")))?,
                track: match row.get::<_, String>(1)?.as_str() {
                    "micro" => Some(Track::Microphone),
                    "sortie" => Some(Track::Output),
                    _ => None,
                },
                start_ms: row.get::<_, i64>(2)? as u64,
                end_ms: row.get::<_, Option<i64>>(3)?.map(|t| t as u64),
                cause: row.get(4)?,
            });
        }
        Ok(items)
    }

    pub(super) fn finish_capture(
        &mut self,
        session: &SessionId,
        ended: i64,
        incomplete: bool,
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE sessions SET ended_utc_ms=?2 WHERE id=?1 AND ended_utc_ms IS NULL",
            params![session.as_str(), ended],
        )?;
        // Une nouvelle capture normale ne comble pas une ancienne lacune.
        if incomplete {
            tx.execute(
                "UPDATE capture_marks SET interrupted=1 WHERE session=?1",
                [session.as_str()],
            )?;
        } else {
            tx.execute(
                "DELETE FROM capture_marks WHERE session=?1 AND interrupted=0",
                [session.as_str()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn interrupted_captures(&self) -> Result<BTreeMap<SessionId, Recovery>, StoreError> {
        let mut stmt=self.conn.prepare(
            "SELECT m.session,s.track,count(DISTINCT s.id),max(s.end_ms)
             FROM capture_marks m LEFT JOIN segments s ON s.session=m.session AND s.stability='final'
             WHERE m.interrupted=1 GROUP BY m.session,s.track")?;
        let mut rows = stmt.query([])?;
        let mut result = BTreeMap::new();
        while let Some(row) = rows.next()? {
            let session = parse(SessionId::new, row.get(0)?)?;
            let mark = result.entry(session).or_insert_with(Recovery::default);
            let Some(track) = row.get::<_, Option<String>>(1)? else {
                continue;
            };
            let index = usize::from(track == "sortie");
            mark.confirmed[index] = row.get::<_, i64>(2)? as u64;
            mark.last_end_ms[index] = row.get::<_, Option<i64>>(3)?.map(|t| t as u64);
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        capture::{backlog, finals::Finals, pcm},
        speech::Final,
    };
    use carnet_core::{RevisionNumber, Segment, SegmentId, Stability};
    use std::time::{Duration, Instant};
    const CHILD: &str = "ZVENO_TEST_C01";
    fn session() -> SessionId {
        SessionId::new("fictive").unwrap()
    }
    fn phrase(n: usize) -> Final {
        Final {
            session: session(),
            segment: Segment {
                id: SegmentId::new(format!("s{n}")).unwrap(),
                track: [Track::Microphone, Track::Output][n],
                revision: RevisionNumber::FIRST,
                stability: Stability::Final,
                text: "Repère fictif".into(),
                start_ms: 0,
            },
            end_ms: 500 + n as u64,
        }
    }

    #[test]
    fn enfant_interrompu() {
        let Some(dir) = std::env::var_os(CHILD) else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let mode = dir.file_name().unwrap().to_str().unwrap();
        let (mut store, _) = Store::open(&dir).unwrap();
        store.begin_session(&session(), 0).unwrap();
        store.reopen_session(&session()).unwrap();
        let audio = [backlog::backlog(), backlog::backlog()];
        let texts = Finals::with_capacity(2);
        if mode == "plein" {
            store.limit_size_to_current(1).unwrap();
        }
        for (i, (tx, _)) in audio.iter().enumerate() {
            let mut item = phrase(i);
            match mode {
                "audio" => {
                    let start = Instant::now();
                    tx.push(pcm::Block {
                        stamp: pcm::Stamp {
                            start,
                            received: start + pcm::PERIOD,
                            sequence: 0,
                        },
                        pcm: [500; pcm::FRAMES],
                        peak: 0.1,
                    })
                    .unwrap();
                }
                "texte" => texts.push(item).unwrap(),
                "plein" => {
                    item.segment.text = "repère ".repeat(100_000);
                    assert!(matches!(store.record_final(&item), Err(StoreError::Full)));
                }
                "commit" => store.record_final(&item).unwrap(),
                _ => unreachable!(),
            }
        }
        let _en_vol = if mode == "texte" {
            assert!(texts.push(phrase(0)).is_err());
            let batch = texts.take(1).unwrap();
            assert_eq!(texts.pending(), 2);
            Some(batch)
        } else {
            None
        };
        std::fs::write(dir.join("pret"), []).unwrap();
        std::thread::sleep(Duration::from_secs(30));
    }

    #[test]
    fn tuer_sur_les_deux_pistes_avant_et_apres_commit() {
        use std::os::unix::process::ExitStatusExt;
        let root = std::env::temp_dir().join(format!(
            "zveno-c01-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        for mode in ["audio", "texte", "plein", "commit"] {
            let dir = root.join(mode);
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "storage::recovery::tests::enfant_interrompu"])
                .env(CHILD, &dir)
                .spawn()
                .unwrap();
            let start = Instant::now();
            while !dir.join("pret").exists() {
                assert!(child.try_wait().unwrap().is_none(), "échec enfant {mode}");
                if start.elapsed() > Duration::from_secs(10) {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("attente {mode}");
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            child.kill().unwrap();
            assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGKILL));
            for _ in 0..2 {
                let (mut store, _) = Store::open(&dir).unwrap();
                let result = store.interrupted_captures().unwrap();
                let expected = if mode == "commit" { [1, 1] } else { [0, 0] };
                assert_eq!(result[&session()].confirmed, expected);
                if mode == "commit" {
                    assert_eq!(result[&session()].last_end_ms, [Some(500), Some(501)]);
                    for n in 0..2 {
                        store.record_final(&phrase(n)).unwrap();
                    }
                    assert_eq!(store.timeline(&session()).unwrap().len(), 2);
                }
                store.integrity_check().unwrap();
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
