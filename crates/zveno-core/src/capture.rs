//! A02 · Une confirmation ouvre au plus un intervalle d'admission.
//! Une pause invalide aussi les lecteurs en démarrage et leurs résultats tardifs.

use std::ops::Range;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window(u64);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Starting,
    Active,
    Paused,
}

#[derive(Default)]
pub struct Capture {
    phase: Phase,
    generation: u64,
    since: Option<Instant>,
    elapsed: Duration,
}

impl Capture {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Après accord explicite, y compris à chaque reprise. Aucun son n'est encore admissible.
    pub fn confirm(&mut self) -> Option<Window> {
        if !matches!(self.phase, Phase::Idle | Phase::Paused) {
            return None;
        }
        self.generation = self.generation.checked_add(1)?;
        if self.phase == Phase::Idle {
            self.elapsed = Duration::ZERO;
        }
        self.phase = Phase::Starting;
        Some(Window(self.generation))
    }

    pub fn current(&self, window: Window) -> bool {
        self.generation == window.0 && matches!(self.phase, Phase::Starting | Phase::Active)
    }

    /// Les deux cibles effectives ont été vérifiées.
    pub fn ready(&mut self, window: Window, now: Instant) -> bool {
        if self.phase != Phase::Starting || !self.current(window) {
            return false;
        }
        self.phase = Phase::Active;
        self.since = Some(now);
        true
    }

    /// Avant toute mise en file. Écarter le bloc entier s'il chevauche une limite.
    pub fn admits(&self, window: Window, span: Range<Instant>, now: Instant) -> bool {
        self.current(window)
            && self.since.is_some_and(|start| start <= span.start)
            && span.start < span.end
            && span.end <= now
    }

    pub fn elapsed(&self, now: Instant) -> Duration {
        self.elapsed
            + self
                .since
                .map_or(Duration::ZERO, |start| now.saturating_duration_since(start))
    }

    pub fn pause(&mut self, now: Instant) {
        if matches!(self.phase, Phase::Starting | Phase::Active) {
            self.elapsed = self.elapsed(now);
            self.since = None;
            self.phase = Phase::Paused;
        }
    }

    pub fn stop(&mut self, now: Instant) {
        self.pause(now);
        self.phase = Phase::Idle;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RevisionNumber, Segment, SegmentId, SessionId, Stability, Track, Transcript};

    #[test]
    fn refus_double_demarrage_et_retours_tardifs() {
        let now = Instant::now();
        let mut capture = Capture::default();
        // Sans confirmation, aucun lecteur, même si un résultat arrive.
        assert!(!capture.ready(Window(0), now));
        assert_eq!(capture.phase(), Phase::Idle);
        let first = capture.confirm().unwrap();
        assert_eq!(capture.confirm(), None);
        capture.pause(now);
        assert!(!capture.ready(first, now));
        let next = capture.confirm().unwrap();
        assert!(!capture.ready(first, now));
        assert!(capture.ready(next, now));
        assert!(!capture.ready(next, now));
        assert_eq!(capture.confirm(), None);
        capture.stop(now);
        assert!(!capture.current(next));
        assert_ne!(capture.confirm(), Some(next));
    }

    #[test]
    fn coupures_et_temoin_sur_les_deux_pistes() {
        let base = Instant::now();
        let at = |ms| base + Duration::from_millis(ms);
        for track in [Track::Microphone, Track::Output] {
            let mut capture = Capture::default();
            let mut buffer = Vec::new();
            let mut push = |capture: &Capture, window, span, now, word| {
                if capture.admits(window, span, at(now)) {
                    buffer.push((window, track, word));
                }
            };
            let first = capture.confirm().unwrap();
            push(&capture, first, at(0)..at(1), 1, "attente");
            assert!(capture.ready(first, at(1)));
            push(&capture, first, at(1)..at(20), 20, "avant");
            push(&capture, first, at(19)..at(21), 20, "chevauchement");
            capture.pause(at(20));
            push(&capture, first, at(20)..at(40), 40, "témoin");
            assert_eq!(capture.elapsed(at(41)), Duration::from_millis(19));
            let second = capture.confirm().unwrap();
            assert!(capture.ready(second, at(41)));
            push(&capture, first, at(42)..at(43), 43, "ancien lecteur");
            push(&capture, second, at(20)..at(40), 43, "témoin retardé");
            push(&capture, second, at(40)..at(42), 43, "chevauchement");
            push(&capture, second, at(41)..at(61), 61, "après");
            capture.pause(at(61));
            capture.stop(at(80));
            push(&capture, second, at(80)..at(90), 90, "après arrêt");
            assert_eq!(capture.phase(), Phase::Idle);
            assert_eq!(capture.elapsed(at(90)), Duration::from_millis(39));
            assert_ne!(first, second);
            assert_eq!(buffer, [(first, track, "avant"), (second, track, "après")]);

            // Double de transcription différée. Une fenêtre ne réutilise jamais le contexte
            // de la précédente, même lorsque le décodage a lieu après l'arrêt.
            let mut transcript = Transcript::new(SessionId::new("essai").unwrap());
            for (window, start_ms, expected) in [(first, 1, "avant"), (second, 41, "après")] {
                let id = SegmentId::new(format!("segment-{start_ms}")).unwrap();
                let text = buffer
                    .iter()
                    .filter(|(w, _, _)| *w == window)
                    .map(|(_, _, word)| *word)
                    .collect::<Vec<_>>()
                    .join(" ");
                transcript
                    .record(Segment {
                        id: id.clone(),
                        revision: RevisionNumber::FIRST,
                        track,
                        start_ms,
                        stability: Stability::Final,
                        text,
                    })
                    .unwrap();
                assert_eq!(transcript.current(&id).unwrap().text, expected);
            }
        }
    }
}
