//! T05 · Segments transcrits en attente d'écriture, entre les travailleurs de parole et le
//! relais du thread de sauvegarde.
//!
//! La file ne dépend pas de l'affichage : sous Wayland, une fenêtre cachée ne reçoit plus
//! d'images et ne doit pas faire perdre de texte. Elle reste bornée (budget ci-dessous) ;
//! au-delà, le segment est refusé et compté par l'appelant.
use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};

use super::journal::Entry;
use crate::speech::Final;

/// Environ 8 h de réunion à deux pistes (≈ 1 000 segments par heure observés), soit
/// quelques mégaoctets de texte au pire. Avant T05 : 128.
pub const CAPACITY: usize = 8_192;
/// Incidents en attente au plus. Au-delà, seuls les compteurs de la capture les signalent.
const NOTES: usize = 1_024;

pub(crate) struct Finals {
    inner: Mutex<Inner>,
    ready: Condvar,
    capacity: usize,
}

#[derive(Default)]
struct Inner {
    items: VecDeque<Final>,
    /// Segments retirés par le relais et pas encore confirmés par la base.
    in_flight: usize,
    /// C13 · Incidents, gardés jusqu'à leur écriture.
    notes: VecDeque<Entry>,
    notes_in_flight: bool,
    closed: bool,
}

impl Default for Finals {
    fn default() -> Self {
        Self::with_capacity(CAPACITY)
    }
}

impl Finals {
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            inner: Mutex::default(),
            ready: Condvar::new(),
            capacity: capacity.max(1),
        }
    }

    /// Ne bloque pas. Rend le segment si la file est pleine ou fermée.
    pub fn push(&self, item: Final) -> Result<(), Final> {
        let mut inner = crate::sync::lock(&self.inner);
        if inner.closed || inner.items.len() >= self.capacity {
            return Err(item);
        }
        inner.items.push_back(item);
        drop(inner);
        self.ready.notify_one();
        Ok(())
    }

    /// Ne bloque pas. Un incident suit le même relais que les segments.
    pub fn note(&self, entry: Entry) {
        let mut inner = crate::sync::lock(&self.inner);
        if !inner.closed && inner.notes.len() < NOTES {
            inner.notes.push_back(entry);
            drop(inner);
            self.ready.notify_one();
        }
    }

    /// Incidents à écrire avec le lot. En cours jusqu'à `done`.
    pub fn take_notes(&self) -> Vec<Entry> {
        let mut inner = crate::sync::lock(&self.inner);
        inner.notes_in_flight = !inner.notes.is_empty();
        inner.notes.drain(..).collect()
    }

    /// Attend un segment ou un incident et retire jusqu'à `max` segments, dans l'ordre. Le lot
    /// est vide s'il n'y a que des incidents. `None` une fois la file fermée. Le lot compte comme en cours jusqu'à `done`.
    pub fn take(&self, max: usize) -> Option<Vec<Final>> {
        let mut inner = crate::sync::lock(&self.inner);
        loop {
            if inner.closed {
                return None;
            }
            if !inner.items.is_empty() || !inner.notes.is_empty() {
                let n = inner.items.len().min(max.max(1));
                let batch: Vec<Final> = inner.items.drain(..n).collect();
                inner.in_flight = batch.len();
                return Some(batch);
            }
            inner = crate::sync::wait(&self.ready, inner);
        }
    }

    /// Segments en file et lot encore sans accusé du relais, sans double comptage.
    #[cfg(test)]
    pub fn pending(&self) -> usize {
        let inner = crate::sync::lock(&self.inner);
        inner.items.len() + inner.in_flight
    }

    pub fn held(&self, remaining: usize) {
        crate::sync::lock(&self.inner).in_flight = remaining;
    }

    /// Le lot retiré par `take` est écrit.
    pub fn done(&self) {
        let mut inner = crate::sync::lock(&self.inner);
        inner.in_flight = 0;
        inner.notes_in_flight = false;
    }

    /// Rien en attente ni en cours d'écriture.
    pub fn is_idle(&self) -> bool {
        let inner = crate::sync::lock(&self.inner);
        inner.items.is_empty()
            && inner.in_flight == 0
            && inner.notes.is_empty()
            && !inner.notes_in_flight
    }

    /// Réveille le relais, qui s'arrête. Les segments restants ne sont plus écrits.
    pub fn close(&self) {
        crate::sync::lock(&self.inner).closed = true;
        self.ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carnet_core::{RevisionNumber, Segment, SegmentId, SessionId, Stability, Track};
    use std::sync::Arc;

    pub(crate) fn item(n: u64) -> Final {
        Final {
            session: SessionId::new("essai").unwrap(),
            segment: Segment {
                id: SegmentId::new(format!("micro-{n}")).unwrap(),
                revision: RevisionNumber::FIRST,
                track: Track::Microphone,
                start_ms: n * 1000,
                stability: Stability::Final,
                text: format!("phrase {n}"),
            },
            end_ms: n * 1000 + 500,
        }
    }

    #[test]
    fn bornee_ordonnee_et_en_cours_jusqu_a_confirmation() {
        let finals = Finals::with_capacity(3);
        for n in 0..3 {
            finals.push(item(n)).unwrap();
        }
        assert_eq!(finals.push(item(3)).unwrap_err(), item(3));
        let batch = finals.take(2).unwrap();
        assert_eq!(batch, vec![item(0), item(1)]);
        assert!(!finals.is_idle());
        finals.push(item(3)).unwrap();
        finals.done();
        assert_eq!(finals.take(10).unwrap(), vec![item(2), item(3)]);
        finals.done();
        assert!(finals.is_idle());
    }

    #[test]
    fn attente_reveillee_par_un_segment_puis_par_la_fermeture() {
        let finals = Arc::new(Finals::default());
        let reader = {
            let finals = finals.clone();
            std::thread::spawn(move || {
                let first = finals.take(8);
                finals.done();
                (first, finals.take(8))
            })
        };
        finals.push(item(7)).unwrap();
        while !finals.is_idle() {
            std::thread::yield_now();
        }
        finals.close();
        let (first, second) = reader.join().unwrap();
        assert_eq!(first, Some(vec![item(7)]));
        assert_eq!(second, None);
        assert!(finals.push(item(8)).is_err());
    }
}
