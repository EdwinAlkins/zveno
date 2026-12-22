//! Seule une confirmation avec l'option de transcription crée ces travailleurs.
//! Un modèle local partagé, deux files et deux contextes totalement indépendants.
use carnet_core::t;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::{State, backlog, finals::Finals, pcm};
use crate::speech;
use carnet_core::{SessionId, Track};

/// Une instance par piste et par ouverture. Ne réveiller le décodeur que pour
/// la parole et ses bords. La conversion et la surveillance voient tous les blocs.
pub(super) struct Feed {
    send: backlog::Producer,
    lead: VecDeque<pcm::Block>,
    tail: usize,
}

impl Feed {
    pub fn new(send: backlog::Producer) -> Self {
        Self {
            send,
            lead: VecDeque::with_capacity(speech::LEAD_BLOCKS),
            tail: 0,
        }
    }

    pub fn push(&mut self, state: &mut State, i: usize, block: pcm::Block) {
        if backlog::is_speech(&block.pcm) {
            // Garder les consonnes faibles qui précèdent le franchissement du seuil.
            for before in self.lead.drain(..) {
                state.enqueue(i, &self.send, before);
            }
            self.tail = speech::QUIET_BLOCKS;
        } else if self.tail != 0 {
            self.tail -= 1;
        } else {
            if self.lead.len() == speech::LEAD_BLOCKS {
                self.lead.pop_front();
                state.totals[i].quiet_skipped += 1;
            }
            self.lead.push_back(block);
            return;
        }
        state.enqueue(i, &self.send, block);
    }

    pub fn close(self, state: &mut State, i: usize) {
        state.totals[i].quiet_skipped += self.lead.len() as u64;
    }
}

pub(super) struct Job<D = speech::Whisper> {
    decoder: Mutex<D>,
    session: SessionId,
    instance: String,
    origin: Instant,
    finals: Arc<Finals>,
}

impl Job {
    pub fn new(
        session: SessionId,
        config: speech::Config,
        origin: Instant,
        finals: Arc<Finals>,
    ) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        Self {
            decoder: Mutex::new(speech::Whisper::new(config)),
            session,
            instance: format!("audio-{nonce:x}-{:x}", std::process::id()),
            origin,
            finals,
        }
    }
}

impl<D: speech::Decoder> Job<D> {
    pub fn consume(&self, state: &Mutex<State>, i: usize, mut inbox: backlog::Consumer) {
        let mut stream = speech::Stream::new(
            &self.decoder,
            self.session.clone(),
            self.instance.clone(),
            [Track::Microphone, Track::Output][i],
            self.origin,
        );
        let mut last = self.origin;
        while let Some(block) = inbox.next() {
            last = block.stamp.start;
            let next = block.stamp.sequence + 1;
            let result = stream.push_buffered(block, || inbox.resumes(next));
            let span = stream.attempt.unwrap_or((last, last + pcm::PERIOD));
            let mut state = crate::sync::lock(state);
            state.totals[i].speech_pending -= 1;
            state.totals[i].speech_progress = Some(Instant::now());
            state.totals[i].cpu_fallback |= stream.cpu_fallback;
            state.deliver(&self.finals, i, span, result);
        }
        let result = stream.finish();
        let span = stream.attempt.unwrap_or((last, last + pcm::PERIOD));
        let mut state = crate::sync::lock(state);
        state.totals[i].cpu_fallback |= stream.cpu_fallback;
        state.deliver(&self.finals, i, span, result);
    }
}

impl State {
    pub(super) fn enqueue(&mut self, i: usize, send: &super::backlog::Producer, block: pcm::Block) {
        use super::backlog::{Placed, Refused};
        let start = block.stamp.start;
        let totals = &mut self.totals[i];
        let reason = match send.push(block) {
            Ok(placed) => {
                if totals.speech_pending == 0 {
                    totals.speech_progress = Some(Instant::now());
                }
                totals.speech_pending += 1;
                totals.max_speech_pending = totals.max_speech_pending.max(totals.speech_pending);
                if placed != Placed::Raw {
                    totals.speech_reserved += 1;
                }
                return;
            }
            Err(Refused::Full) => t!("Tampon de transcription plein", "Transcription buffer full"),
            Err(Refused::Closed) => t!("Transcription interrompue", "Transcription interrupted"),
        };
        totals.speech_lost += 1;
        self.lose(1, i, start);
        let totals = &mut self.totals[i];
        totals.speech_error = Some((start.duration_since(self.origin.unwrap_or(start)), reason));
    }

    pub(super) fn deliver(
        &mut self,
        finals: &Finals,
        i: usize,
        (at, end): (Instant, Instant),
        result: Result<Option<speech::Final>, &'static str>,
    ) {
        let totals = &mut self.totals[i];
        let reason = match result {
            Ok(Some(mut item)) => {
                let delay = self.origin.map(|origin| {
                    origin
                        .elapsed()
                        .saturating_sub(std::time::Duration::from_millis(item.end_ms))
                });
                let base = self.base.as_millis() as u64;
                crate::log::debug(
                    "transcription.passage",
                    &[
                        ("piste", super::PISTES[i].into()),
                        ("duree", end.saturating_duration_since(at).into()),
                        ("retard", delay.unwrap_or_default().into()),
                    ],
                );
                item.segment.start_ms += base;
                item.end_ms += base;
                if finals.push(item).is_ok() {
                    totals.speech_delay = delay;
                    totals.max_speech_delay = totals.max_speech_delay.max(delay);
                    return;
                }
                totals.discarded_finals += 1;
                t!(
                    "Sauvegarde du verbatim saturée",
                    "Transcript saving is overloaded"
                )
            }
            Ok(None) => return,
            Err(reason) => {
                totals.decode_failures += 1;
                reason
            }
        };
        let duration = at.duration_since(self.origin.unwrap_or(at));
        totals.speech_error = Some((duration, reason));
        self.note(
            super::journal::Kind::Untranscribed,
            Some(i),
            at,
            Some(end),
            reason,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dernier_delai_et_pic_restent_distincts_des_echecs_de_traitement() {
        let origin = Instant::now() - std::time::Duration::from_secs(5);
        let mut state = State {
            origin: Some(origin),
            ..Default::default()
        };
        let mut item = speech::Final {
            session: SessionId::new("essai").unwrap(),
            segment: carnet_core::Segment {
                id: carnet_core::SegmentId::new("micro-1").unwrap(),
                revision: carnet_core::RevisionNumber::FIRST,
                track: Track::Microphone,
                start_ms: 0,
                stability: carnet_core::Stability::Final,
                text: "repère".into(),
            },
            end_ms: 1000,
        };
        let finals = Finals::with_capacity(2);
        state.deliver(&finals, 0, (origin, origin), Ok(Some(item.clone())));
        let peak = state.totals[0].speech_delay.unwrap();
        assert!(peak.as_secs() >= 4);
        item.end_ms = 4800;
        state.deliver(&finals, 0, (origin, origin), Ok(Some(item.clone())));
        assert!(state.totals[0].speech_delay.unwrap() < peak);
        state.deliver(&finals, 0, (origin, origin), Ok(Some(item)));
        state.deliver(&finals, 0, (origin, origin), Err("Échec du moteur"));
        let totals = state.totals[0];
        assert_eq!(totals.max_speech_delay, Some(peak));
        assert_eq!((totals.decode_failures, totals.discarded_finals), (1, 1));
        assert_eq!(totals.speech_lost, 0);
        assert_eq!(finals.take(8).map(|b| b.len()), Some(2));
        assert!(state.totals[1].speech_error.is_none());
    }

    struct Witness;

    impl speech::Decoder for Witness {
        fn decode(&mut self, pcm: &[i16]) -> Result<String, &'static str> {
            assert!(pcm.iter().any(|&v| v > 1000));
            Ok("repère".into())
        }
    }

    fn replay(blocks: impl Iterator<Item = (u32, i16)>) -> Replayed {
        let origin = Instant::now();
        let (send, receive) = backlog::backlog();
        let mut feed = Feed::new(send);
        let mut state = State::default();
        for (sequence, value) in blocks {
            let start = origin + pcm::PERIOD * sequence;
            feed.push(
                &mut state,
                0,
                pcm::Block {
                    stamp: pcm::Stamp {
                        sequence: sequence.into(),
                        start,
                        received: start + pcm::PERIOD,
                    },
                    pcm: [value; pcm::FRAMES],
                    peak: 0.0,
                },
            );
        }
        feed.close(&mut state, 0);
        let state = Mutex::new(state);
        Job {
            decoder: Mutex::new(Witness),
            session: SessionId::new("essai").unwrap(),
            instance: "simulation".into(),
            origin,
            finals: Arc::default(),
        }
        .written(&state, receive)
    }

    /// Segments écrits par le relais, dans l'ordre.
    struct Replayed {
        state: State,
        finals: Vec<speech::Final>,
    }

    impl Job<Witness> {
        fn written(&self, state: &Mutex<State>, receive: backlog::Consumer) -> Replayed {
            self.consume(state, 0, receive);
            let state = std::mem::take(&mut *state.lock().unwrap());
            assert_eq!(state.totals[0].speech_pending, 0);
            assert_eq!(state.totals[0].speech_lost, 0);
            let mut finals = Vec::new();
            while !self.finals.is_idle() {
                finals.extend(self.finals.take(usize::MAX).unwrap());
                self.finals.done();
            }
            Replayed { state, finals }
        }
    }

    #[test]
    fn retard_mesure_meme_si_la_suite_est_silencieuse() {
        let mut state = State::default();
        let totals = &mut state.totals[0];
        let now = Instant::now();
        totals.speech_pending = 1;
        totals.speech_progress = Some(now - std::time::Duration::from_secs(65));
        assert_eq!(totals.speech_wait(now).as_secs(), 65);
        totals.speech_pending = 0;
        assert!(totals.speech_wait(now).is_zero());
    }

    #[test]
    fn silence_et_souffle_ne_remplissent_pas_la_file() {
        let Replayed { state, finals } =
            replay((0..6000).map(|i| (i, if i % 2 == 0 { 0 } else { 200 })));
        assert!(finals.is_empty());
        assert_eq!(state.totals[0].max_speech_pending, 0);
        assert_eq!(state.totals[0].quiet_skipped, 6000);
    }

    #[test]
    fn silence_filtre_avant_la_file_sans_decaler_les_mots() {
        let Replayed { state, finals } = replay((0..6001).map(|i| {
            (
                i,
                if matches!(i, 0..10 | 5999..=6000) {
                    1500
                } else {
                    0
                },
            )
        }));
        let stats = state.totals[0];
        // 10 blocs, 400 ms de fin, 300 ms de contexte et les deux derniers blocs.
        assert_eq!(stats.max_speech_pending, 47);
        assert_eq!(stats.quiet_skipped, 6001 - 47);
        assert_eq!(stats.speech_reserved, 0);
        assert_eq!(finals.len(), 2);
        assert_eq!(finals[0].end_ms, 200);
        assert_eq!(finals[1].segment.start_ms, 119_980);
        assert_eq!(finals[1].end_ms, 120_020);
    }

    #[test]
    fn reprise_deja_en_file_regroupee_sauf_trou() {
        let blocks = (0..70).map(|i| (i, if matches!(i, 0..10 | 40..50) { 1500 } else { 0 }));
        let joined = replay(blocks.clone());
        let state = &joined.state;
        assert_eq!(state.totals[0].discarded_finals, 0);
        assert_eq!(joined.finals.len(), 1);
        assert_eq!(joined.finals[0].end_ms, 1000);
        let split = replay(blocks.filter(|&(i, _)| i != 36));
        assert_eq!(split.finals.len(), 2);
        assert_eq!(split.finals[0].end_ms, 200);
        assert_eq!(split.finals[1].segment.start_ms, 800);
    }

    #[test]
    fn lecteur_de_transcription_ferme_signale_sans_confusion_avec_la_saturation() {
        let origin = Instant::now();
        let mut state = State {
            origin: Some(origin),
            ..Default::default()
        };
        let (send, receive) = super::super::backlog::backlog();
        drop(receive);
        state.enqueue(
            1,
            &send,
            pcm::Block {
                stamp: pcm::Stamp {
                    sequence: 0,
                    start: origin,
                    received: origin + pcm::PERIOD,
                },
                pcm: [0; pcm::FRAMES],
                peak: 0.0,
            },
        );
        let totals = state.totals[1];
        assert_eq!((totals.speech_pending, totals.speech_lost), (0, 1));
        assert_eq!(totals.speech_error.unwrap().1, "Transcription interrompue");
    }

    #[test]
    fn surcharge_de_deux_minutes_gardee_sans_perte() {
        let origin = Instant::now();
        let mut state = State {
            origin: Some(origin),
            ..Default::default()
        };
        let window = state.capture.confirm().unwrap();
        assert!(state.ready(window, origin));
        let (mut input, mut converter) = pcm::queue(16_000, 1, 1).unwrap();
        let (send, receive) = super::super::backlog::backlog();
        let marker = 0.5_f32.to_le_bytes().repeat(pcm::FRAMES);
        let silence = [0; pcm::FRAMES * 4];
        // Retenir le consommateur jusqu'à l'arrêt, sans ralentir la conversion : la première
        // minute attend brute, la suite passe par la réserve (silence condensé).
        for sequence in 0..=6000 {
            let end = origin + pcm::PERIOD * (sequence + 1);
            // Le premier repère dure 200 ms : plus court, il serait écarté comme un bruit bref.
            let data: &[u8] = if matches!(sequence, 0..=9 | 5999 | 6000) {
                &marker
            } else {
                &silence
            };
            assert!(state.observe(window, 0, end, data, &mut input));
            let block = converter.next().unwrap().unwrap();
            state.converted(window, 0, &block);
            state.enqueue(0, &send, block);
        }
        state.pause(origin + pcm::PERIOD * 6001);
        let totals = state.totals[0];
        assert_eq!((totals.converted, totals.lost, totals.delays), (6001, 0, 0));
        assert_eq!((totals.speech_pending, totals.speech_lost), (6001, 0));
        assert_eq!(
            (totals.max_speech_pending, totals.decode_failures),
            (6001, 0)
        );
        assert_eq!(
            totals.speech_reserved,
            6001 - super::super::backlog::HOT_BLOCKS as u64
        );
        assert!(totals.speech_error.is_none());
        drop(send);
        let state = Mutex::new(state);
        let job = Job {
            decoder: Mutex::new(Witness),
            session: SessionId::new("essai").unwrap(),
            instance: "simulation".into(),
            origin,
            finals: Arc::default(),
        };
        let Replayed { finals, .. } = job.written(&state, receive);
        // Le dernier repère, passé par la réserve compressée, est bien transcrit à sa place.
        assert_eq!(finals.len(), 2);
        assert_eq!(finals[0].end_ms, 200);
        assert_eq!(finals[1].segment.start_ms, 119_980);
        assert_eq!(finals[1].end_ms, 120_020);
    }
}
