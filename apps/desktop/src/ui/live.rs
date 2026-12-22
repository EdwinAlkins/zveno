//! L03 · Propositions pendant la réunion : cadence, réglage et rappel discret.
use super::{Carnet, Request, theme};
use crate::storage::{LiveStage, LiveState};
use carnet_core::SessionId;
use carnet_core::{t, tf};
use eframe::egui;
use std::time::{Duration, Instant};

pub(super) const KEY: &str = "propositions_direct";
const EVERY: Duration = Duration::from_secs(15);
/// Au-delà, la transcription passe avant : pas de nouvelle tranche.
const LATE: Duration = Duration::from_secs(20);

#[derive(Debug, Default)]
pub(super) struct Live {
    pub on: bool,
    session: Option<SessionId>,
    /// Capture terminée, dernière tranche à lancer.
    last: bool,
    asked: bool,
    next: Option<Instant>,
    waiting: usize,
}

impl Live {
    pub fn new(on: bool) -> Self {
        Self {
            on,
            ..Default::default()
        }
    }
}

impl Carnet {
    pub(super) fn live_tick(&mut self, now: Instant) {
        if !self.live.on || self.local.is_none() {
            self.live.session = None;
            return;
        }
        let capturing = self.capture_session.clone();
        let stage = match (&capturing, &self.live.session) {
            (Some(current), known) if known.as_ref() != Some(current) => {
                self.live = Live::new(true);
                self.live.session = capturing;
                LiveStage::Start
            }
            (Some(_), _) => {
                self.live.last = false;
                LiveStage::Step
            }
            (None, Some(_)) => {
                if !self.live.last {
                    self.live.last = true;
                    self.live.next = None;
                }
                LiveStage::Last
            }
            (None, None) => return,
        };
        if self.live.asked || self.live.next.is_some_and(|t| now < t) {
            return;
        }
        let status = self.recorder.status();
        if stage == LiveStage::Step && status.totals.iter().any(|t| t.speech_wait(now) > LATE) {
            return;
        }
        let (Some(session), Some(local)) = (self.live.session.clone(), self.local.clone()) else {
            return;
        };
        self.live.next = Some(now + EVERY);
        if self
            .send(Request::Live {
                session,
                stage,
                local,
            })
            .is_ok()
        {
            self.live.asked = true;
        }
    }

    /// Une dernière tranche reste à lancer : continuer, même fenêtre masquée.
    pub(super) fn live_pending(&self) -> bool {
        self.live.last && self.live.session.is_some()
    }

    pub(super) fn live_received(
        &mut self,
        session: SessionId,
        stage: LiveStage,
        result: Result<LiveState, String>,
    ) {
        if self.live.session.as_ref() != Some(&session) {
            return;
        }
        self.live.asked = false;
        match result {
            Ok(state) => {
                self.live.waiting = state.waiting;
                if stage == LiveStage::Last && state.done {
                    self.live.session = None;
                }
            }
            // Facultatif : la capture et le compte rendu continuent sans lui.
            Err(_) if stage == LiveStage::Last => self.live.session = None,
            Err(_) => {}
        }
    }

    /// Rappel en tête du verbatim, seulement pendant la réunion.
    pub(super) fn live_hint(&mut self, ui: &mut egui::Ui, session: &SessionId) {
        if self.live.session.as_ref() != Some(session) || self.live.waiting == 0 {
            return;
        }
        let label = match self.live.waiting {
            1 => t!("1 proposition à relire", "1 suggestion to review").to_owned(),
            n => tf!("{n} propositions à relire", "{n} suggestions to review"),
        };
        if ui
            .add(theme::secondary(ui, &label))
            .on_hover_text(t!("Décisions, actions et questions relevées. Rien n'est ajouté à la note sans votre accord.", "Decisions, actions and questions found. Nothing is added to the note without your approval."))
            .clicked()
        {
            self.show_review();
        }
    }

    pub(super) fn live_settings(&mut self, ui: &mut egui::Ui) {
        theme::section(
            ui,
            t!("Pendant la réunion", "During the meeting"),
            t!(
                "Zveno relève décisions, actions et questions au fil de la réunion, sur cet ordinateur. Vous les validez dans la relecture. Le processeur travaille davantage pendant l'enregistrement.",
                "Zveno picks up decisions, actions and questions during the meeting, on this computer. You approve them in the review. The processor works harder while recording."
            ),
        );
        let mut on = self.live.on;
        if theme::checkbox(
            ui,
            self.local.is_some(),
            &mut on,
            t!(
                "Proposer décisions et actions en direct",
                "Suggest decisions and actions live"
            ),
        )
        .changed()
        {
            self.live.on = on;
            self.save_preference(KEY, if on { "oui" } else { "non" });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::{LocalConfig, LocalTransport};
    use crate::storage::Store;
    use carnet_core::{RevisionNumber, Segment, SegmentId, Stability, Track};
    use std::os::unix::fs::PermissionsExt;

    /// De la capture à la relecture, sans micro : faux moteur, passages déposés dans la file.
    #[test]
    fn propositions_pendant_la_capture_puis_derniere_tranche_a_la_fin() {
        let dir = std::env::temp_dir().join(format!("zveno-l03-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (store, book) = Store::open(&dir).unwrap();
        let program = dir.join("moteur");
        std::fs::write(&program, "#!/bin/sh\nprintf '1\\t1\\t1\\tready\\n'\nwhile read n; do head -c \"$n\" >/dev/null; printf '5\\t5\\t5\\t{\"propositions\":[{\"type\":\"decision\",\"texte\":\"Garder Markdown\",\"preuves\":[1]}]}\\n'; done\n").unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut carnet = Carnet::new(store, book, || {});
        carnet.local = Some(std::sync::Arc::new(LocalTransport::new(LocalConfig {
            gpu_program: None,
            program,
            model: dir.join("modele.gguf"),
            gpu: false,
        })));
        carnet.new_note();
        let session = carnet.current_session().unwrap().clone();
        assert!(carnet.send(Request::ReopenSession(session.clone())).is_ok());
        carnet.capture_session = Some(session.clone());
        // Réglage coupé : rien ne part.
        carnet.live_tick(Instant::now());
        assert!(carnet.live.session.is_none());
        carnet.live.on = true;

        let start = Instant::now();
        let mut clock = start;
        let mut wait = |carnet: &mut Carnet, done: &dyn Fn(&Carnet) -> bool| {
            while !done(carnet) {
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "propositions bloquées · {:?} · {:?} · {:?}",
                    carnet.live,
                    carnet.verbatim.error,
                    carnet.reading.error
                );
                // Le temps de la cadence avance plus vite que l'horloge.
                clock += Duration::from_secs(1);
                // Pas `tick` : sans vrai lecteur, il terminerait aussitôt la capture.
                while let Ok(ack) = carnet.acks.try_recv() {
                    carnet.on_ack(ack, clock);
                }
                carnet.live_tick(clock);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&mut carnet, &|c| c.live.session.is_some() && !c.live.asked);
        let say = |carnet: &Carnet, n: u64, text: String| {
            let segment = Segment {
                id: SegmentId::new(format!("p{n}")).unwrap(),
                revision: RevisionNumber::FIRST,
                track: Track::Output,
                start_ms: n * 5000,
                stability: Stability::Final,
                text,
            };
            let item = crate::speech::Final {
                session: session.clone(),
                end_ms: segment.start_ms + 4000,
                segment,
            };
            carnet.recorder.finals().push(item).unwrap();
        };
        say(&carnet, 1, "On garde Markdown. ".repeat(100));
        wait(&mut carnet, &|c| c.live.waiting == 1);
        assert!(carnet.capture_session.is_some(), "proposée avant la fin");

        say(&carnet, 2, "Fin de réunion, on garde Markdown.".into());
        while carnet.recorder.draining() {
            std::thread::sleep(Duration::from_millis(5));
        }
        carnet.finish_capture(false);
        wait(&mut carnet, &|c| c.live.last);
        assert!(carnet.live_pending());
        wait(&mut carnet, &|c| !c.live_pending());
        let (store, _) = carnet.shutdown().unwrap();
        assert_eq!(
            store.load_proposals(&session).unwrap().len(),
            1,
            "redite écartée"
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
