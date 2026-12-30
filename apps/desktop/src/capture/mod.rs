//! Une paire de lecteurs neuve par confirmation. La parole locale exige un accord distinct.

use zveno_core::t;
mod align;
pub mod backlog;
pub(crate) mod dictation;
pub(crate) mod echo;
pub(crate) mod finals;
mod graph;
pub mod journal;
pub(crate) mod meter;
mod voice;
use crate::speech;
pub mod meeting_apps;
pub mod parec;
pub mod pcm;
mod session;
pub mod sources;
pub mod watchdog;

use std::io::{BufRead, BufReader};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use journal::{Entry, Incident};
use sources::{Inventory, Kind, Source};
use zveno_core::SessionId;
use zveno_core::capture::{Capture, Phase, Window};

#[derive(Clone)]
pub(crate) struct Selection {
    pub mic: Source,
    pub monitor: Source,
    pub default_sink: Option<String>,
}

impl Selection {
    fn verify(&self, inventory: &Inventory) -> Result<(), &'static str> {
        if self.mic.kind != Kind::Microphone
            || !matches!(self.monitor.kind, Kind::Monitor { .. })
            || self.default_sink != inventory.default_sink
            || !inventory.sources.contains(&self.mic)
            || !inventory.sources.contains(&self.monitor)
        {
            return Err(t!(
                "Les sources ont changé. Vérifiez à nouveau les deux pistes.",
                "The sources have changed. Check both tracks again."
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct Totals {
    pub speech_delay: Option<Duration>,
    pub max_speech_delay: Option<Duration>,
    pub speech_pending: u64,
    speech_progress: Option<Instant>,
    pub max_speech_pending: u64,
    /// Silence hors contexte écarté avant la file de transcription, sans perte de capture.
    pub quiet_skipped: u64,
    pub cpu_fallback: bool,
    /// Blocs passés par la réserve de forte charge (silence condensé ou parole compressée).
    pub speech_reserved: u64,
    pub speech_lost: u64,
    pub decode_failures: u64,
    pub discarded_finals: u64,
    pub speech_error: Option<(Duration, &'static str)>,
    pub received: u64,
    pub converted: u64,
    pub max_pending: u64,
    pub lost: u64,
    pub last_gap: Option<(Duration, pcm::Loss)>,
    pub interruption: Option<(Duration, &'static str)>,
    due: Option<Instant>,
    pub delays: u64,
    pub worst_delay: Option<(Duration, Duration)>,
}

impl Totals {
    /// La file ne grossit plus pendant les silences. Une phrase bloquée dans
    /// le moteur doit néanmoins déclencher l'alerte même si personne ne reparle.
    pub fn speech_wait(&self, now: Instant) -> Duration {
        if self.speech_pending == 0 {
            return Duration::ZERO;
        }
        let stalled = self
            .speech_progress
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at));
        stalled.max(pcm::PERIOD * self.speech_pending as u32)
    }

    pub fn pending(&self) -> u64 {
        self.received - self.converted - self.lost
    }

    // Un lecteur peut livrer plusieurs blocs d'un coup après une attente. Mesurer
    // le retard sans inventer de pertes ni modifier la position dans le PCM.
    fn finish_wait(&mut self, origin: Option<Instant>, now: Instant) -> Option<Duration> {
        let due = self.due.take()?;
        let delay = now.saturating_duration_since(due);
        if delay <= Duration::from_secs(1) {
            return None;
        }
        self.delays += 1;
        if self.worst_delay.is_none_or(|(_, worst)| delay > worst) {
            self.worst_delay = Some((due.duration_since(origin.unwrap_or(due)), delay));
        }
        Some(delay)
    }
}

#[derive(Default)]
struct State {
    capture: Capture,
    transcribing: bool,
    origin: Option<Instant>,
    missing: [bool; 2],
    report: bool,
    totals: [Totals; 2],
    levels: [Option<(Instant, f32)>; 2],
    reason: Option<&'static str>,
    /// Séance transcrite et file commune aux passages et aux incidents.
    journal: Option<(SessionId, Arc<finals::Finals>)>,
    /// Position de `origin` dans la séance, enregistrements précédents compris.
    base: Duration,
    /// Blocs perdus puis refusés par la transcription, regroupés par piste.
    losses: [[Option<(Instant, Instant)>; 2]; 2],
}

fn losses() -> [(journal::Kind, &'static str); 2] {
    [
        (
            journal::Kind::Lost,
            t!("Conversion audio en retard", "Audio conversion is behind"),
        ),
        (
            journal::Kind::Untranscribed,
            t!("Transcription en retard", "Transcription is behind"),
        ),
    ]
}

const PISTES: [&str; 2] = ["micro", "sortie"];

fn track(i: usize) -> zveno_core::Track {
    [zveno_core::Track::Microphone, zveno_core::Track::Output][i]
}

impl State {
    fn position(&self, at: Instant) -> u64 {
        let origin = self.origin.unwrap_or(at);
        (self.base + at.saturating_duration_since(origin)).as_millis() as u64
    }

    fn note(
        &self,
        kind: journal::Kind,
        i: Option<usize>,
        start: Instant,
        end: Option<Instant>,
        cause: &'static str,
    ) {
        let level = match kind {
            journal::Kind::Pause | journal::Kind::Stop => crate::log::Level::Info,
            _ => crate::log::Level::Warn,
        };
        let took = end.map_or(Duration::ZERO, |end| end.saturating_duration_since(start));
        crate::log::write(
            level,
            "capture.incident",
            &[
                ("type", kind.code().into()),
                ("piste", i.map_or("toutes", |i| PISTES[i]).into()),
                (
                    "position",
                    Duration::from_millis(self.position(start)).into(),
                ),
                ("duree", took.into()),
                ("cause", cause.into()),
            ],
        );
        if let Some((session, finals)) = &self.journal {
            let start_ms = self.position(start);
            finals.note(Entry::Incident(
                session.clone(),
                Incident {
                    kind,
                    track: i.map(track),
                    start_ms,
                    end_ms: end.map(|end| self.position(end).max(start_ms)),
                    cause: cause.to_owned(),
                },
            ));
        }
    }

    /// Une surcharge refuse des blocs de 20 ms. En faire un intervalle, pas des centaines.
    fn lose(&mut self, which: usize, i: usize, start: Instant) {
        let end = start + pcm::PERIOD;
        self.settle_losses(i, start);
        let span = self.losses[which][i].get_or_insert((start, end));
        span.1 = span.1.max(end);
    }

    /// Écrit les pertes finies depuis plus d'une seconde.
    fn settle_losses(&mut self, i: usize, now: Instant) {
        for (which, (kind, cause)) in losses().into_iter().enumerate() {
            if let Some((start, end)) = self.losses[which][i]
                && now.saturating_duration_since(end) > Duration::from_secs(1)
            {
                self.losses[which][i] = None;
                self.note(kind, Some(i), start, Some(end), cause);
            }
        }
    }

    fn flush_losses(&mut self) {
        for i in 0..2 {
            for (which, (kind, cause)) in losses().into_iter().enumerate() {
                if let Some((start, end)) = self.losses[which][i].take() {
                    self.note(kind, Some(i), start, Some(end), cause);
                }
            }
        }
    }

    fn end_wait(&mut self, i: usize, now: Instant) {
        if let Some(delay) = self.totals[i].finish_wait(self.origin, now)
            && let Some(start) = now.checked_sub(delay)
        {
            self.note(journal::Kind::NoData, Some(i), start, Some(now), "");
        }
    }

    /// Fin d'une fenêtre qui recevait du son. Un démarrage avorté laisse l'incident précédent.
    fn close(&mut self, now: Instant, kind: journal::Kind, cause: &'static str) {
        self.finish_waits(now);
        let active = self.capture.phase() == Phase::Active;
        self.capture.pause(now);
        if active {
            self.note(kind, None, now, None, cause);
        }
    }

    fn ready(&mut self, window: Window, now: Instant) -> bool {
        if !self.capture.ready(window, now) {
            return false;
        }
        for stats in &mut self.totals {
            stats.due = Some(now + pcm::PERIOD);
        }
        crate::log::info(
            "capture.active",
            &[
                ("transcription", self.transcribing.into()),
                ("position", Duration::from_millis(self.position(now)).into()),
            ],
        );
        if let Some((session, finals)) = &self.journal {
            finals.note(Entry::Resumed(session.clone(), self.position(now)));
        }
        true
    }

    /// Compteurs de chaque piste, sans aucun contenu.
    fn measure(&self, event: &'static str) {
        for (i, t) in self.totals.iter().enumerate() {
            crate::log::info(
                event,
                &[
                    ("piste", PISTES[i].into()),
                    ("blocs_recus", t.received.into()),
                    ("blocs_perdus", t.lost.into()),
                    ("attentes", t.delays.into()),
                    ("parole_en_attente", t.speech_pending.into()),
                    ("parole_en_attente_max", t.max_speech_pending.into()),
                    ("parole_perdue", t.speech_lost.into()),
                    ("echecs_decodage", t.decode_failures.into()),
                    ("passages_perdus", t.discarded_finals.into()),
                    ("retard", t.speech_delay.unwrap_or_default().into()),
                    ("retard_max", t.max_speech_delay.unwrap_or_default().into()),
                    ("repli_processeur", t.cpu_fallback.into()),
                ],
            );
        }
        crate::log::info("memoire", &[("zveno_mio", crate::log::own_memory().into())]);
    }

    fn finish_waits(&mut self, now: Instant) {
        for i in 0..2 {
            self.end_wait(i, now);
        }
    }

    fn pause(&mut self, now: Instant) {
        self.close(now, journal::Kind::Pause, "");
    }

    fn snapshot(&self, now: Instant) -> ([Totals; 2], [Option<Duration>; 2]) {
        // Évaluer l'attente en cours sur une copie. Les rafraîchissements de
        // l'interface ne comptent jamais deux fois le même incident.
        let mut totals = self.totals;
        let waiting = totals.each_mut().map(|t| t.finish_wait(self.origin, now));
        (totals, waiting)
    }

    fn interrupt(&mut self, window: Window, reason: &'static str) {
        if self.capture.current(window) {
            self.close(Instant::now(), journal::Kind::Interruption, reason);
            self.reason = Some(reason);
        }
    }

    fn disconnect(&mut self, window: Window, track: usize, now: Instant, why: &'static str) {
        if self.missing[track] || !self.capture.current(window) {
            return;
        }
        self.missing[track] = true;
        self.levels[track] = None;
        self.end_wait(track, now);
        if self.capture.phase() == Phase::Active {
            self.note(journal::Kind::Track, Some(track), now, None, why);
        }
        let at = now.duration_since(self.origin.unwrap_or(now));
        self.totals[track].interruption = Some((at, why));
        if self.capture.phase() == Phase::Starting || self.missing == [true; 2] {
            self.interrupt(
                window,
                t!(
                    "Pistes indisponibles. Vérifiez les sources avant de reprendre.",
                    "Tracks unavailable. Check the sources before resuming."
                ),
            );
        }
    }

    fn observe(
        &mut self,
        window: Window,
        track: usize,
        end: Instant,
        pcm: &[u8],
        input: &mut pcm::Input,
    ) -> bool {
        if self.missing[track] || !self.capture.current(window) {
            return false;
        }
        if self.capture.admits(window, end - pcm::PERIOD..end, end) {
            self.end_wait(track, end);
            let totals = &mut self.totals[track];
            totals.due = Some(end + pcm::PERIOD);
            totals.received += 1;
            if let Err(gap) = input.push(end, Some(pcm)) {
                self.gap(window, track, gap);
            } else {
                totals.max_pending = totals.max_pending.max(totals.pending());
            }
        }
        true
    }

    fn gap(&mut self, window: Window, track: usize, gap: pcm::Gap) {
        self.lose(0, track, gap.stamp.start);
        let totals = &mut self.totals[track];
        totals.lost += 1;
        totals.last_gap = Some((
            gap.stamp
                .start
                .duration_since(self.origin.unwrap_or(gap.stamp.start)),
            gap.cause,
        ));
        if matches!(gap.cause, pcm::Loss::Invalid | pcm::Loss::Closed) {
            self.interrupt(
                window,
                t!(
                    "Conversion audio interrompue.",
                    "Audio conversion interrupted."
                ),
            );
        }
    }

    fn converted(&mut self, window: Window, track: usize, block: &pcm::Block) {
        self.totals[track].converted += 1;
        self.settle_losses(track, block.stamp.start);
        if self.capture.current(window) && !self.missing[track] {
            self.levels[track] = Some((block.stamp.received, block.peak));
        }
    }
}

pub(crate) struct Status {
    pub phase: Phase,
    pub elapsed: Duration,
    pub levels: [Option<f32>; 2],
    pub reason: Option<&'static str>,
    pub closing: bool,
    pub missing: [bool; 2],
    pub waiting: [Option<Duration>; 2],
    pub totals: [Totals; 2],
    pub report: bool,
    pub transcribing: bool,
}

#[derive(Default)]
pub(crate) struct Recorder {
    state: Arc<Mutex<State>>,
    /// T05 · Vidée par le relais du thread de sauvegarde, pas par l'affichage.
    finals: Arc<finals::Finals>,
    worker: Option<thread::JoinHandle<()>>,
    /// Méthode des prochaines captures.
    pub echo: echo::Method,
}

impl Recorder {
    pub fn status(&self) -> Status {
        let state = crate::sync::lock(&self.state);
        let now = Instant::now();
        let phase = state.capture.phase();
        let (totals, waiting) = state.snapshot(now);
        Status {
            phase,
            elapsed: state.capture.elapsed(now),
            levels: state.levels.map(|reading| {
                reading.and_then(|(time, peak)| {
                    (phase == Phase::Active && now.duration_since(time) < Duration::from_secs(1))
                        .then_some(peak)
                })
            }),
            reason: state.reason,
            missing: state.missing,
            waiting,
            totals,
            report: state.report,
            transcribing: state.transcribing,
            closing: matches!(phase, Phase::Idle | Phase::Paused)
                && self.worker.as_ref().is_some_and(|job| !job.is_finished()),
        }
    }

    pub fn finals(&self) -> Arc<finals::Finals> {
        self.finals.clone()
    }

    /// Son encore à transcrire, ou segments pas encore écrits en base.
    pub fn draining(&self) -> bool {
        self.status().closing || !self.finals.is_idle()
    }

    pub fn confirm(
        &mut self,
        selection: Selection,
        // Séance, moteur, et position de la séance où reprendre.
        voice: Option<(SessionId, speech::Config, Duration)>,
    ) {
        if self.worker.as_ref().is_some_and(|job| !job.is_finished()) {
            return;
        }
        let state = self.state.clone();
        let window = {
            let mut state = crate::sync::lock(&state);
            if state.capture.phase() == Phase::Idle {
                state.totals = [Totals::default(); 2];
                state.origin = Some(Instant::now());
                state.base = Duration::ZERO;
            }
            // L'horloge du processus s'arrête en veille, pas celle de la séance.
            if let (Some((_, _, at)), Some(origin)) = (&voice, state.origin) {
                state.base = state.base.max(at.saturating_sub(origin.elapsed()));
            }
            state.journal = voice
                .as_ref()
                .map(|(session, ..)| (session.clone(), self.finals.clone()));
            let Some(window) = state.capture.confirm() else {
                return;
            };
            state.transcribing = voice.is_some();
            state.reason = None;
            state.levels = [None; 2];
            state.missing = [false; 2];
            state.report = false;
            window
        };
        let job = voice.map(|(session, config, _)| {
            voice::Job::new(
                session,
                config,
                crate::sync::lock(&state).origin.unwrap(),
                self.finals.clone(),
            )
        });
        crate::log::info(
            "capture.demande",
            &[("transcription", job.is_some().into())],
        );
        let echo = self.echo;
        self.worker = Some(thread::spawn(move || {
            if let Err(reason) = run(&state, window, selection, job.as_ref(), echo) {
                crate::log::warn("capture.arretee", &[("cause", reason.into())]);
                crate::sync::lock(&state).interrupt(window, reason);
            }
            let mut state = crate::sync::lock(&state);
            state.flush_losses();
            state.measure("capture.bilan");
        }));
    }

    pub fn pause(&self) {
        crate::sync::lock(&self.state).pause(Instant::now());
    }

    pub fn stop(&self, report: bool) {
        let mut state = crate::sync::lock(&self.state);
        state.report = report && state.capture.phase() != Phase::Idle;
        let now = Instant::now();
        state.close(now, journal::Kind::Stop, "");
        state.capture.stop(now);
        state.reason = None;
    }

    pub fn shutdown(&mut self) {
        self.stop(false);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(
    state: &Mutex<State>,
    window: Window,
    selection: Selection,
    job: Option<&voice::Job>,
    method: echo::Method,
) -> Result<(), &'static str> {
    let session = session::Session::watch()?;
    selection.verify(&sources::probe().map_err(|_| {
        t!(
            "Impossible de revérifier les sources audio.",
            "Could not check the audio sources again."
        )
    })?)?;
    let current = || crate::sync::lock(state).capture.current(window);
    // Sans transcription, le son n'est pas lu.
    let reference = job.is_some().then(echo::Reference::new);
    let headphones = selection.monitor.on_ears();
    crate::log::info(
        "capture.sources",
        &[
            ("micro", selection.mic.bus_code().into()),
            ("sortie", selection.monitor.bus_code().into()),
            ("casque_declare", headphones.into()),
        ],
    );
    let reference = reference.as_ref();
    thread::scope(|scope| {
        let (tx, rx) = mpsc::sync_channel(4);
        let mut streams = [None, None];
        // La pause n'attend ni une lecture PCM, ni un événement de la piste silencieuse.
        let result = (|| {
            for (track, source) in [&selection.mic, &selection.monitor].into_iter().enumerate() {
                session.check()?;
                if !current() {
                    return Ok(());
                }
                let channels = source.channels();
                let (stream, pcm, log) = parec::Stream::open(&source.name, channels)
                    .map_err(|_| t!("Impossible de lancer parec.", "Could not start parec."))?;
                streams[track] = Some(stream);
                let (mut input, converter) =
                    pcm::queue(parec::SAMPLE_RATE as usize, channels, pcm::CAPACITY)
                        .expect("format PCM du lecteur");
                let mut speech = job.map(|job| {
                    let (send, receive) = backlog::backlog();
                    scope.spawn(move || job.consume(state, track, receive));
                    voice::Feed::new(send)
                });
                scope.spawn(move || {
                    let mut canceller = reference
                        .filter(|_| track == 0)
                        .map(|r| echo::Canceller::new(r.clone(), method, headphones));
                    for result in converter {
                        match result {
                            Ok(block) => {
                                crate::sync::lock(state).converted(window, track, &block);
                                if track == 1
                                    && let Some(reference) = reference
                                {
                                    reference.push(&block);
                                }
                                // Le calcul se fait sans tenir le verrou.
                                let block = match &mut canceller {
                                    Some(canceller) => canceller.push(block),
                                    None => Some(block),
                                };
                                if let (Some(feed), Some(block)) = (&mut speech, block) {
                                    feed.push(&mut crate::sync::lock(state), track, block);
                                }
                            }
                            Err(gap) => crate::sync::lock(state).gap(window, track, gap),
                        }
                    }
                    if let Some(mut canceller) = canceller {
                        while let Some(block) = canceller.next() {
                            if let Some(feed) = &mut speech {
                                feed.push(&mut crate::sync::lock(state), track, block);
                            }
                        }
                        canceller.report();
                    }
                    if let Some(feed) = speech {
                        feed.close(&mut crate::sync::lock(state), track);
                    }
                });
                let audio = tx.clone();
                scope.spawn(move || {
                    parec::read_blocks(pcm, channels, |block| {
                        let end = Instant::now();
                        state
                            .lock()
                            .unwrap()
                            .observe(window, track, end, block, &mut input)
                    });
                    let _ = audio.send((
                        track,
                        Err(t!("Flux audio interrompu", "Audio stream interrupted")),
                    ));
                });
                let events = tx.clone();
                scope.spawn(move || {
                    for line in BufReader::new(log).lines().map_while(Result::ok) {
                        if let Some(result) = parec::diagnostic(&line, &source.name, source.index)
                            && (events.send((track, result)).is_err() || result.is_err())
                        {
                            return;
                        }
                    }
                    let _ = events.send((
                        track,
                        Err(t!(
                            "Connexion audio interrompue",
                            "Audio connection interrupted"
                        )),
                    ));
                });
            }

            let deadline = Instant::now() + Duration::from_secs(5);
            drop(tx);
            let mut watch = graph::Watch::new();
            let mut connected = [false; 2];
            let mut measure = crate::log::Every::new(Duration::from_secs(60));
            measure.due();
            while current() {
                session.check()?;
                if measure.due() {
                    crate::sync::lock(state).measure("capture.mesure");
                }
                let mut faults = watch.poll(&selection);
                match rx.recv_timeout(Duration::from_millis(10)) {
                    Ok((track, Ok(()))) => {
                        connected[track] = true;
                        if connected == [true; 2] {
                            crate::sync::lock(state).ready(window, Instant::now());
                        }
                    }
                    Ok((track, Err(reason))) => faults[track] = Some(reason),
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(t!("Lecteurs arrêtés.", "Readers stopped."));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                for (track, fault) in faults.into_iter().enumerate() {
                    if let Some(why) = fault {
                        state
                            .lock()
                            .unwrap()
                            .disconnect(window, track, Instant::now(), why);
                        streams[track].take();
                    }
                }
                if connected != [true; 2] && Instant::now() >= deadline {
                    return Err(t!(
                        "Impossible de confirmer les deux pistes.",
                        "Could not confirm both tracks."
                    ));
                }
            }
            Ok(())
        })();
        if let Err(reason) = result {
            crate::sync::lock(state).interrupt(window, reason);
        }
        // Fermer les tubes avant d'attendre les lecteurs, y compris si un seul a pu démarrer.
        drop(rx);
        drop(streams);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Selection, Inventory) {
        let inventory = sources::parse_inventory(
            br#"{"server_name":"test","server_version":"1","default_sink_name":"sortie"}"#,
            br#"[{"name":"micro","index":1,"description":"Micro"},
                 {"name":"retour","index":2,"description":"Retour","monitor_source":"sortie"}]"#,
        )
        .unwrap();
        let selection = Selection {
            mic: inventory.sources[0].clone(),
            monitor: inventory.sources[1].clone(),
            default_sink: inventory.default_sink.clone(),
        };
        (selection, inventory)
    }

    #[test]
    fn aucune_substitution_entre_le_choix_et_la_confirmation() {
        let (selection, inventory) = setup();
        assert_eq!(selection.verify(&inventory), Ok(()));
        let mut changed = inventory.clone();
        changed.sources[0].index += 10;
        assert!(selection.verify(&changed).is_err());
        let mut changed = inventory.clone();
        changed.default_sink = Some("casque".into());
        assert!(selection.verify(&changed).is_err());
        let mut changed = inventory;
        changed.sources.pop();
        assert!(selection.verify(&changed).is_err());
    }

    #[test]
    fn deux_lecteurs_pcm_coupure_et_reprise_sur_nouveaux_flux() {
        let mut state = State::default();
        let first = state.capture.confirm().unwrap();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let inject = |state: &mut State, window, ms, peak: f32| {
            for track in 0..2 {
                let pcm = peak
                    .to_le_bytes()
                    .repeat(parec::FRAMES_PER_BLOCK * (track + 1));
                let (mut input, converter) = pcm::queue(48_000, track + 1, 1).unwrap();
                parec::read_blocks(&pcm[..], track + 1, |block| {
                    state.observe(window, track, at(ms), block, &mut input)
                });
                drop(input);
                for result in converter {
                    state.converted(window, track, &result.unwrap());
                }
            }
        };
        inject(&mut state, first, 20, 1.0);
        assert_eq!(state.levels, [None; 2]);
        assert!(state.ready(first, at(21)));
        inject(&mut state, first, 41, 0.25);
        state.pause(at(42));
        inject(&mut state, first, 62, 1.0);
        assert_eq!(state.levels, [Some((at(41), 0.25)); 2]);
        let second = state.capture.confirm().unwrap();
        state.levels = [None; 2];
        assert!(state.ready(second, at(70)));
        inject(&mut state, second, 89, 1.0);
        inject(&mut state, first, 91, 1.0);
        state.interrupt(first, "Erreur de l'ancien lecteur");
        assert_eq!(state.levels, [None; 2]);
        inject(&mut state, second, 110, 0.5);
        state.interrupt(second, "Veille");
        assert_eq!(state.capture.phase(), Phase::Paused);
        state.capture.stop(at(130));
        inject(&mut state, second, 150, 1.0);
        assert_eq!(state.levels, [Some((at(110), 0.5)); 2]);
    }

    #[test]
    fn lecteur_bloque_silence_et_livraison_groupee_sur_deux_pistes() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let mut state = State {
            origin: Some(origin),
            ..Default::default()
        };
        let window = state.capture.confirm().unwrap();
        assert!(state.ready(window, origin));
        let (mut output, mut converter) = pcm::queue(16_000, 1, 1).unwrap();
        let silence = [0; 1280];
        for n in 1..=60 {
            let now = at(20 * n);
            assert!(state.observe(window, 1, now, &silence, &mut output));
            state.converted(window, 1, &converter.next().unwrap().unwrap());
            if n == 51 {
                assert_eq!(state.snapshot(now).1, [None; 2]);
                assert!(!state.ready(window, now));
            }
        }
        for ms in [1021, 1100, 1200] {
            let (totals, waiting) = state.snapshot(at(ms));
            assert_eq!(waiting, [Some(Duration::from_millis(ms - 20)), None]);
            assert_eq!(totals.map(|t| t.delays), [1, 0]);
        }
        let (mut mic, mut converter) = pcm::queue(16_000, 1, 2).unwrap();
        for _ in 0..2 {
            assert!(state.observe(window, 0, at(1250), &silence, &mut mic));
            state.converted(window, 0, &converter.next().unwrap().unwrap());
        }
        let (totals, waiting) = state.snapshot(at(1251));
        assert_eq!(waiting, [None; 2]);
        assert_eq!(totals.map(|t| t.delays), [1, 0]);
        assert_eq!(
            totals[0].worst_delay,
            Some((pcm::PERIOD, Duration::from_millis(1230)))
        );
        assert_eq!(totals.map(|t| t.lost), [0, 0]);
        assert_eq!(totals.map(|t| t.converted), [2, 60]);
        assert_eq!(state.capture.phase(), Phase::Active);
    }

    #[test]
    fn bilan_fige_a_la_coupure_et_reprise_sans_compter_la_pause() {
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let mut state = State {
            origin: Some(origin),
            ..Default::default()
        };
        let first = state.capture.confirm().unwrap();
        assert!(state.ready(first, at(3000)));
        state.disconnect(first, 1, at(4000), "Perte de sortie");
        state.pause(at(4500));
        assert_eq!(state.snapshot(at(9000)).1, [None; 2]);
        assert_eq!(state.totals.map(|t| t.delays), [1, 0]);
        let second = state.capture.confirm().unwrap();
        state.missing = [false; 2];
        assert!(state.ready(second, at(10000)));
        assert_eq!(state.snapshot(at(10020)).1, [None; 2]);
        let (mut input, _converter) = pcm::queue(16_000, 1, 1).unwrap();
        assert!(!state.observe(first, 0, at(10700), &[0; 1280], &mut input));
        assert!(state.observe(second, 0, at(11100), &[0; 1280], &mut input));
        state.pause(at(11110));
        assert_eq!(state.totals.map(|t| t.delays), [2, 1]);
        assert_eq!(
            state.totals[0].worst_delay,
            Some((Duration::from_millis(3020), Duration::from_millis(1480)))
        );
    }

    #[test]
    fn arret_sans_premier_bloc_conserve_un_incident_par_piste() {
        let recorder = Recorder::default();
        {
            let mut state = crate::sync::lock(&recorder.state);
            let origin = Instant::now() - Duration::from_secs(2);
            state.origin = Some(origin);
            let window = state.capture.confirm().unwrap();
            assert!(state.ready(window, origin));
        }
        recorder.stop(true);
        let report = recorder.status();
        assert!(report.report);
        assert_eq!(report.waiting, [None; 2]);
        for stats in report.totals {
            assert_eq!((stats.delays, stats.received, stats.lost), (1, 0, 0));
            assert_eq!(
                stats.worst_delay,
                Some((pcm::PERIOD, report.elapsed - pcm::PERIOD))
            );
        }
    }

    #[test]
    fn debranchement_en_silence_la_sortie_continue_sans_substitution() {
        let (selection, mut inventory) = setup();
        assert_eq!(graph::changed(&selection, &inventory), [None; 2]);
        inventory.sources[1].active_port = Some("casque".into());
        assert_eq!(
            graph::changed(&selection, &inventory),
            [None, Some("Port ou profil modifié")]
        );
        inventory.sources[1].active_port = None;
        inventory.sources.remove(0);
        let faults = graph::changed(&selection, &inventory);
        assert_eq!(faults, [Some("Source débranchée"), None]);
        let origin = Instant::now();
        let mut state = State {
            origin: Some(origin),
            ..Default::default()
        };
        let window = state.capture.confirm().unwrap();
        state.ready(window, origin);
        let at = origin + Duration::from_secs(5);
        state.disconnect(window, 0, at, faults[0].unwrap());
        assert_eq!(state.capture.phase(), Phase::Active);
        assert_eq!(
            state.totals[0].interruption.unwrap().0,
            Duration::from_secs(5)
        );
        let (mut input, mut converter) = pcm::queue(16_000, 1, 1).unwrap();
        let silence = [0; 320 * 4];
        assert!(!state.observe(window, 0, at, &silence, &mut input));
        assert!(state.observe(window, 1, at, &silence, &mut input));
        state.converted(window, 1, &converter.next().unwrap().unwrap());
        assert_eq!(state.levels, [None, Some((at, 0.0))]);
        state.disconnect(window, 1, at, "Perte de sortie");
        assert_eq!(state.capture.phase(), Phase::Paused);
    }

    #[test]
    fn arret_sans_attendre_le_consommateur_puis_vidage_des_seuls_blocs_admis() {
        let recorder = Recorder::default();
        let origin = Instant::now();
        let (mut input, converter) = pcm::queue(16_000, 1, pcm::CAPACITY).unwrap();
        let window = {
            let mut state = crate::sync::lock(&recorder.state);
            let window = state.capture.confirm().unwrap();
            state.ready(window, origin);
            state.origin = Some(origin);
            for i in 1..=35 {
                state.observe(window, 0, origin + pcm::PERIOD * i, &[0; 1280], &mut input);
            }
            window
        };
        recorder.stop(true);
        assert_eq!(recorder.status().phase, Phase::Idle);
        let counters = recorder.status().totals[0];
        assert_eq!(counters.pending(), 25);
        assert_eq!(counters.max_pending, 25);
        assert_eq!(counters.lost, 10);
        assert_eq!(
            counters.last_gap,
            Some((Duration::from_millis(680), pcm::Loss::Full))
        );
        drop(input);
        for block in converter {
            recorder
                .state
                .lock()
                .unwrap()
                .converted(window, 0, &block.unwrap());
        }
        let counters = recorder.status().totals[0];
        assert_eq!(counters.converted, 25);
        assert_eq!(counters.pending(), 0);
        assert_eq!(counters.max_pending, 25);
        assert_eq!(recorder.status().levels, [None; 2]);
    }

    /// Reprise, veille, périphérique, moteur en panne : horloge simulée, aucune entrée ouverte.
    #[test]
    fn journal_des_incidents_d_une_seance_reprise() {
        use journal::Kind::{self, *};
        let origin = Instant::now();
        let at = |ms| origin + Duration::from_millis(ms);
        let finals = Arc::new(finals::Finals::default());
        let session = SessionId::new("fictive").unwrap();
        let mut state = State {
            origin: Some(origin),
            base: Duration::from_secs(100), // Un premier enregistrement a déjà eu lieu.
            journal: Some((session, finals.clone())),
            ..Default::default()
        };
        type Seen = (Option<Kind>, Option<usize>, u64, Option<u64>);
        let read = || -> Vec<Seen> {
            finals
                .take_notes()
                .into_iter()
                .map(|entry| match entry {
                    Entry::Resumed(_, ms) => (None, None, ms, None),
                    Entry::Incident(_, i) => (
                        Some(i.kind),
                        i.track.map(|t| usize::from(t != track(0))),
                        i.start_ms,
                        i.end_ms,
                    ),
                })
                .collect()
        };
        let first = state.capture.confirm().unwrap();
        assert!(state.ready(first, at(0)));
        assert_eq!(read(), [(None, None, 100_000, None)]);

        // 40 blocs perdus de suite puis un isolé, bien plus tard : deux intervalles.
        let gap = |ms| pcm::Gap {
            stamp: pcm::Stamp {
                sequence: 0,
                start: at(ms),
                received: at(ms),
            },
            cause: pcm::Loss::Full,
        };
        for n in 0..40 {
            state.gap(first, 0, gap(200 + n * 20));
        }
        state.gap(first, 0, gap(5_000));
        assert_eq!(read(), [(Some(Lost), Some(0), 100_200, Some(101_000))]);

        // Whisper échoue sur une phrase : l'intervalle est celui de la parole.
        state.deliver(&finals, 1, (at(6_000), at(7_500)), Err("Moteur interrompu"));
        assert_eq!(
            read(),
            [(Some(Untranscribed), Some(1), 106_000, Some(107_500))]
        );

        // Micro débranché, puis veille. Les attentes de données sont closes à chaque étape.
        state.totals = Default::default();
        state.disconnect(first, 0, at(8_000), "Source débranchée");
        state.close(at(9_000), Interruption, "Veille");
        state.flush_losses();
        assert_eq!(
            read(),
            [
                (Some(Track), Some(0), 108_000, None),
                (Some(Interruption), None, 109_000, None),
                (Some(Lost), Some(0), 105_000, Some(105_020)),
            ]
        );

        // Un démarrage abandonné n'ajoute rien, l'incident ouvert continue.
        state.capture.confirm().unwrap();
        state.close(at(9_500), Stop, "");
        assert!(read().is_empty());
        state.missing = [false; 2];
        let second = state.capture.confirm().unwrap();
        assert!(state.ready(second, at(60_000)));
        // Serveur muet 4 s sur la sortie seulement, puis pause demandée.
        state.totals[0].due = None;
        state.end_wait(1, at(64_020));
        state.pause(at(65_000));
        assert_eq!(
            read(),
            [
                (None, None, 160_000, None),
                (Some(NoData), Some(1), 160_020, Some(164_020)),
                (Some(Pause), None, 165_000, None),
            ]
        );
    }

    #[test]
    fn position_d_un_passage_apres_un_premier_enregistrement() {
        let origin = Instant::now();
        let finals = finals::Finals::default();
        let mut state = State {
            origin: Some(origin),
            base: Duration::from_secs(600),
            ..Default::default()
        };
        let item = speech::Final {
            session: SessionId::new("fictive").unwrap(),
            segment: zveno_core::Segment {
                id: zveno_core::SegmentId::new("micro-0").unwrap(),
                revision: zveno_core::RevisionNumber::FIRST,
                track: track(0),
                start_ms: 1_000,
                stability: zveno_core::Stability::Final,
                text: "Repère".into(),
            },
            end_ms: 2_000,
        };
        state.deliver(&finals, 0, (origin, origin), Ok(Some(item)));
        let kept = &finals.take(1).unwrap()[0];
        assert_eq!((kept.segment.start_ms, kept.end_ms), (601_000, 602_000));
    }
}
