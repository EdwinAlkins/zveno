//! Chaque POST attend un accord durable de l'unique écrivain. Aucune dépendance
//! aux accusés de la fenêtre. La réservation survit à la disparition du travail.
use super::{Store, StoreError};
use crate::inference::{RemoteConfig, Stop, TransportError};
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::{Arc, mpsc};
use std::time::Duration;

enum Action {
    Reserve(RemoteConfig, Stop, u64),
    Settle(i64, Option<u64>),
}
type ResultId = Result<i64, TransportError>;
type Letter = (Action, mpsc::SyncSender<ResultId>);

#[derive(Clone, Debug)]
pub(crate) struct Meter(Arc<mpsc::Sender<Letter>>);
impl Meter {
    fn ask(&self, action: Action) -> ResultId {
        let (send, recv) = mpsc::sync_channel(1);
        self.0
            .send((action, send))
            .map_err(|_| TransportError::Interrupted)?;
        recv.recv_timeout(Duration::from_secs(10))
            .map_err(|_| TransportError::Interrupted)?
    }
    pub(crate) fn reserve(&self, config: &RemoteConfig, stop: &Stop, amount: u64) -> ResultId {
        self.ask(Action::Reserve(config.clone(), stop.clone(), amount))
    }
    pub(crate) fn settle(&self, id: i64, amount: Option<u64>) -> Result<(), TransportError> {
        self.ask(Action::Settle(id, amount)).map(|_| ())
    }
}

pub(super) struct Ledger {
    pub meter: Meter,
    inbox: mpsc::Receiver<Letter>,
}
impl Default for Ledger {
    fn default() -> Self {
        let (send, inbox) = mpsc::channel();
        Self {
            meter: Meter(Arc::new(send)),
            inbox,
        }
    }
}
impl Ledger {
    pub fn active(&self) -> bool {
        Arc::strong_count(&self.meter.0) > 1
    }
}

fn month(db: &Connection) -> rusqlite::Result<String> {
    db.query_row("SELECT strftime('%Y-%m','now')", [], |row| row.get(0))
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct TokenBalance {
    pub reported: u64,
    pub reserved: u64,
    pub uncertain: u64,
}
impl TokenBalance {
    pub fn total(self) -> u64 {
        self.reported + self.reserved + self.uncertain
    }
}

fn balance(db: &Connection, month: &str) -> rusqlite::Result<TokenBalance> {
    db.query_row(
        "SELECT coalesce((SELECT tokens FROM token_usage WHERE month=?1),0),
         coalesce(sum(estimate) FILTER (WHERE uncertain=0),0),
         coalesce(sum(estimate) FILTER (WHERE uncertain=1),0)
         FROM token_reservations WHERE month=?1",
        [month],
        |r| {
            Ok(TokenBalance {
                reported: r.get::<_, i64>(0)? as u64,
                reserved: r.get::<_, i64>(1)? as u64,
                uncertain: r.get::<_, i64>(2)? as u64,
            })
        },
    )
}

fn committed(db: &Connection, month: &str) -> rusqlite::Result<u64> {
    Ok(balance(db, month)?.total())
}

fn settle(db: &Connection, id: i64, usage: Option<u64>) -> rusqlite::Result<()> {
    let Some(usage) = usage else {
        db.execute(
            "UPDATE token_reservations SET uncertain=1 WHERE id=?1",
            [id],
        )?;
        return Ok(());
    };
    let entry: Option<String> = db
        .query_row(
            "DELETE FROM token_reservations WHERE id=?1 RETURNING month",
            [id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(month) = entry
        && usage > 0
    {
        db.execute("INSERT INTO token_usage(month,tokens) VALUES(?1,?2)
            ON CONFLICT(month) DO UPDATE SET tokens=min(9223372036854775807,tokens+excluded.tokens)",
            params![month,usage.min(i64::MAX as u64) as i64])?;
    }
    Ok(())
}

impl Store {
    pub fn token_balance(&self) -> Result<TokenBalance, StoreError> {
        Ok(balance(&self.conn, &month(&self.conn)?)?)
    }

    /// Y compris les réservations et les appels dont la facture reste inconnue.
    pub fn tokens_this_month(&self) -> Result<u64, StoreError> {
        Ok(committed(&self.conn, &month(&self.conn)?)?)
    }
    /// Revenir à une sauvegarde plus ancienne ne rend aucun crédit supplémentaire.
    pub(super) fn keep_token_floor(&self, active: &Store) -> Result<(), StoreError> {
        let month = month(&self.conn)?;
        let before = committed(&active.conn, &month)?;
        let after = committed(&self.conn, &month)?;
        if before > after {
            self.conn.execute(
                "INSERT INTO token_reservations(month,estimate,uncertain) VALUES(?1,?2,1)",
                params![month, (before - after).min(i64::MAX as u64) as i64],
            )?;
        }
        // Un ancien accord ne réactive pas un fournisseur retiré depuis la copie.
        if self.remote_settings()?.is_some_and(|s| s.consent)
            && self.remote_settings()? != active.remote_settings()?
        {
            self.conn
                .execute("UPDATE remote_settings SET consent_utc_ms=NULL", [])?;
        }
        // L10 · De même, une copie ne rouvre pas l'accès des agents fermé depuis.
        if active.preference(crate::mcp::KEY)?.as_deref() != Some("oui") {
            self.conn
                .execute("DELETE FROM preferences WHERE key=?1", [crate::mcp::KEY])?;
        }
        Ok(())
    }

    pub(super) fn account(&self) {
        for (action, reply) in self.ledger.inbox.try_iter().take(32) {
            let result = self
                .account_one(action)
                .unwrap_or(Err(TransportError::Interrupted));
            let _ = reply.send(result);
        }
    }
    fn account_one(&self, action: Action) -> Result<ResultId, StoreError> {
        let tx = self.conn.unchecked_transaction()?;
        let id = match action {
            Action::Reserve(config, stop, requested) => {
                let Some(settings) = self
                    .remote_settings()?
                    .filter(|s| s.consent && s.config == config && !stop.cancelled())
                else {
                    return Ok(Err(TransportError::Interrupted));
                };
                let month = month(&tx)?;
                let available = settings
                    .monthly_tokens
                    .saturating_sub(committed(&tx, &month)?);
                if requested > available {
                    return Ok(Err(TransportError::TokenLimit {
                        requested,
                        available,
                    }));
                }
                tx.execute(
                    "INSERT INTO token_reservations(month,estimate) VALUES(?1,?2)",
                    params![month, requested as i64],
                )?;
                tx.last_insert_rowid()
            }
            Action::Settle(id, usage) => {
                settle(&tx, id, usage)?;
                id
            }
        };
        tx.commit()?;
        Ok(Ok(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn double_confirmation_et_changement_de_mois() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(include_str!("migrations/009_voie_distante.sql"))
            .unwrap();
        db.execute_batch(include_str!("migrations/012_tokens.sql"))
            .unwrap();
        db.execute_batch("INSERT INTO token_reservations(month,estimate) VALUES ('2026-12',70000),('2027-01',10000)").unwrap();
        settle(&db, 1, Some(300)).unwrap();
        settle(&db, 1, Some(300)).unwrap();
        settle(&db, 2, None).unwrap();
        assert_eq!(committed(&db, "2026-12").unwrap(), 300);
        assert_eq!(committed(&db, "2027-01").unwrap(), 10000);
        settle(&db, 2, Some(0)).unwrap();
        assert_eq!(committed(&db, "2027-01").unwrap(), 0);
    }
}
