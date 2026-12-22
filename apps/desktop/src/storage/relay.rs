//! T05 · Relais du verbatim : écrit les segments transcrits sans attendre l'affichage.
//!
//! Avant, la boucle egui retirait les segments un par un et attendait l'accusé de chacun.
//! Sous Wayland, une fenêtre cachée ne reçoit plus d'images : la file se remplissait et
//! les segments suivants étaient perdus. Le relais vide `capture::finals` par lots vers le
//! thread de sauvegarde. La réponse lui revient directement, hors de la file d'accusés,
//! que seule l'interface vide. L'interface lit ensuite le bilan quand elle se réveille.
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::Request;
use crate::capture::finals::Finals;
use crate::speech::Final;

/// Segments au plus par demande au thread de sauvegarde.
pub const BATCH: usize = 64;
/// Segments écrits gardés pour l'affichage. Au-delà, il relit la séance en base.
pub const SHOWN: usize = 512;

/// Reprise automatique après une panne : une fenêtre cachée ne montre pas « Réessayer ».
const RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(60);

/// Réponse du thread de sauvegarde à un lot, dans l'ordre du lot, après le commit.
#[derive(Debug, Default)]
pub struct Written {
    pub saved: Vec<Final>,
    /// Séance supprimée, verbatim purgé ou passage retiré : écartés, comme demandé.
    pub erased: usize,
    /// Refusés pour toujours : écartés pour laisser passer les suivants.
    pub rejected: usize,
    /// Erreur et segments non écrits, à commencer par celui qui a échoué.
    pub failed: Option<(String, Vec<Final>)>,
}

/// Bilan depuis la dernière lecture par l'interface.
#[derive(Debug, Default)]
pub struct Report {
    /// Segments écrits, au plus `SHOWN`.
    pub saved: Vec<Final>,
    /// Des segments écrits n'ont pas été gardés ici : relire la séance.
    pub overflow: bool,
    /// Nombre total de segments écrits.
    pub count: usize,
    /// Segments refusés définitivement, donc absents de la base.
    pub rejected: usize,
    /// Incidents ajoutés à la chronologie : la relire.
    pub noted: bool,
    /// Écriture suspendue jusqu'à `retry`. Reste affichée tant qu'elle dure.
    pub error: Option<String>,
}

#[derive(Default)]
struct Shared {
    report: Report,
    retry: bool,
    stop: bool,
}

type Signal = Arc<(Mutex<Shared>, Condvar)>;

pub(super) struct Relay {
    shared: Signal,
    finals: Arc<Finals>,
    thread: Option<JoinHandle<()>>,
}

impl Relay {
    pub fn spawn(
        finals: Arc<Finals>,
        requests: SyncSender<Request>,
        notify: impl Fn() + Send + 'static,
    ) -> Self {
        Self::spawn_with(finals, requests, notify, RETRY)
    }

    fn spawn_with(
        finals: Arc<Finals>,
        requests: SyncSender<Request>,
        notify: impl Fn() + Send + 'static,
        delay: Duration,
    ) -> Self {
        let shared = Signal::default();
        let thread = {
            let (shared, finals) = (shared.clone(), finals.clone());
            std::thread::Builder::new()
                .name("carnet-verbatim".into())
                .spawn(move || run(&finals, &requests, &shared, notify, delay))
                .expect("thread du verbatim")
        };
        Self {
            shared,
            finals,
            thread: Some(thread),
        }
    }

    /// Ne bloque pas plus qu'une écriture de compteurs.
    pub fn report(&self) -> Report {
        let mut shared = crate::sync::lock(&self.shared.0);
        let report = std::mem::take(&mut shared.report);
        shared.report.error = report.error.clone();
        report
    }

    pub fn retry(&self) {
        let mut shared = crate::sync::lock(&self.shared.0);
        shared.retry = true;
        shared.report.error = None;
        self.shared.1.notify_all();
    }

    /// Demande l'arrêt sans attendre : le lot en cours se termine, les suivants restent.
    pub fn stop(&self) {
        crate::sync::lock(&self.shared.0).stop = true;
        self.shared.1.notify_all();
        self.finals.close();
    }

    pub fn join(&mut self) {
        self.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.join();
    }
}

fn run(
    finals: &Finals,
    requests: &SyncSender<Request>,
    shared: &Signal,
    notify: impl Fn(),
    first: Duration,
) {
    let mut delay = first;
    let (reply, replies) = mpsc::sync_channel(1);
    let mut held = Vec::new();
    let mut notes = Vec::new();
    loop {
        if held.is_empty() && notes.is_empty() {
            match finals.take(BATCH) {
                Some(batch) => {
                    held = batch;
                    notes = finals.take_notes();
                }
                None => return,
            }
        }
        if crate::sync::lock(&shared.0).stop {
            return;
        }
        let items = std::mem::take(&mut held);
        if requests
            .send(Request::Voice {
                items,
                notes: notes.clone(),
                reply: reply.clone(),
            })
            .is_err()
        {
            return;
        }
        let Ok(written) = replies.recv() else { return };
        crate::log::debug(
            "verbatim.ecriture",
            &[
                ("passages", written.saved.len().into()),
                ("incidents", notes.len().into()),
            ],
        );
        if written.rejected > 0 {
            crate::log::error("verbatim.refus", &[("passages", written.rejected.into())]);
        }
        let mut state = crate::sync::lock(&shared.0);
        let report = &mut state.report;
        report.count += written.saved.len();
        report.rejected += written.rejected;
        let room = SHOWN.saturating_sub(report.saved.len());
        report.overflow |= written.saved.len() > room;
        report.saved.extend(written.saved.into_iter().take(room));
        let Some((error, rest)) = written.failed else {
            report.error = None;
            report.noted |= !notes.is_empty();
            notes.clear();
            delay = first;
            drop(state);
            finals.done();
            notify();
            continue;
        };
        // Garder le lot. Reprendre après un délai, ou dès que l'utilisateur le demande.
        crate::log::error(
            "verbatim.echec",
            &[("en_attente", rest.len().into()), ("reprise", delay.into())],
        );
        report.error = Some(error);
        finals.held(rest.len());
        held = rest;
        state.retry = false;
        drop(state);
        notify();
        let mut state = crate::sync::lock(&shared.0);
        let start = Instant::now();
        while !state.retry && !state.stop {
            let Some(left) = delay.checked_sub(start.elapsed()).filter(|d| !d.is_zero()) else {
                break;
            };
            state = crate::sync::wait_timeout(&shared.1, state, left);
        }
        delay = (delay * 2).min(MAX_RETRY);
        if state.stop {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carnet_core::{RevisionNumber, Segment, SegmentId, SessionId, Stability, Track};

    fn item(n: u64) -> Final {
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

    /// Faux thread de sauvegarde : échoue une fois sur le segment `fail`.
    fn store(fail: Option<u64>) -> (SyncSender<Request>, std::thread::JoinHandle<Vec<Final>>) {
        let (send, inbox) = mpsc::sync_channel::<Request>(4);
        let thread = std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut fail = fail;
            for request in inbox {
                let Request::Voice { items, reply, .. } = request else {
                    panic!("demande inattendue")
                };
                let mut saved = Vec::new();
                let mut items = items.into_iter();
                let mut failed = None;
                while let Some(item) = items.next() {
                    if fail.is_some_and(|n| item.segment.start_ms == n * 1000) {
                        fail = None;
                        failed = Some((
                            "disque plein".to_string(),
                            [item].into_iter().chain(items).collect(),
                        ));
                        break;
                    }
                    kept.push(item.clone());
                    saved.push(item);
                }
                let _ = reply.send(Written {
                    saved,
                    failed,
                    ..Default::default()
                });
            }
            kept
        });
        (send, thread)
    }

    fn until(mut ready: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ready() {
            assert!(start.elapsed() < Duration::from_secs(5), "délai dépassé");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn ecrit_tout_sans_lecteur_d_affichage_au_dela_de_l_ancienne_borne() {
        let finals = Arc::new(Finals::default());
        let (send, saver) = store(None);
        let mut relay = Relay::spawn(finals.clone(), send, || {});
        // 1 000 segments : l'ancienne file de 128 en aurait perdu 872 sans affichage.
        for n in 0..1000 {
            finals.push(item(n)).unwrap();
        }
        until(|| finals.is_idle());
        let report = relay.report();
        assert_eq!(report.count, 1000);
        assert!(report.overflow);
        assert_eq!(report.saved.len(), SHOWN);
        assert_eq!(report.saved[0], item(0));
        assert!(report.error.is_none());
        assert_eq!(relay.report().count, 0);
        relay.join();
        let kept = saver.join().unwrap();
        assert_eq!(kept, (0..1000).map(item).collect::<Vec<_>>());
    }

    #[test]
    fn echec_garde_le_lot_jusqu_a_la_reprise_sans_doublon() {
        let finals = Arc::new(Finals::default());
        let (send, saver) = store(Some(2));
        let mut relay = Relay::spawn(finals.clone(), send, || {});
        for n in 0..5 {
            finals.push(item(n)).unwrap();
        }
        let mut seen = 0;
        until(|| {
            let report = relay.report();
            seen += report.count;
            report.error.is_some()
        });
        assert!(!finals.is_idle(), "le lot en échec reste en cours");
        assert_eq!(finals.pending(), 3);
        assert_eq!(relay.report().error.as_deref(), Some("disque plein"));
        relay.retry();
        until(|| finals.is_idle());
        seen += relay.report().count;
        assert_eq!(seen, 5);
        relay.join();
        assert_eq!(saver.join().unwrap(), (0..5).map(item).collect::<Vec<_>>());
    }

    #[test]
    fn panne_passagere_reprise_sans_clic() {
        let finals = Arc::new(Finals::default());
        let (send, saver) = store(Some(1));
        let delay = Duration::from_millis(200);
        let mut relay = Relay::spawn_with(finals.clone(), send, || {}, delay);
        for n in 0..3 {
            finals.push(item(n)).unwrap();
        }
        until(|| relay.report().error.is_some());
        until(|| finals.is_idle());
        assert!(relay.report().error.is_none());
        relay.join();
        assert_eq!(saver.join().unwrap(), (0..3).map(item).collect::<Vec<_>>());
    }
}
