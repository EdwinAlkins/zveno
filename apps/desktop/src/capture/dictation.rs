//! E04 · Dictée : le micro par défaut, transcrit phrase par phrase pour l'éditeur. Un seul flux,
//! ouvert par un geste, fermé par un second ou après une minute sans parole. Le son reste en
//! mémoire bornée, jamais sur le disque, et aucun passage n'entre dans le verbatim.
use super::{
    backlog, graph, parec, pcm,
    session::Session,
    sources::{self, Kind},
};
use crate::speech::{Config, Decoder, Stream, Whisper};
use carnet_core::{SessionId, Track, t};
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Un micro oublié ne reste pas ouvert.
const SILENCE: Duration = Duration::from_secs(60);
/// Phrases en attente d'affichage. Au-delà, la transcription attend, pas la capture.
const PHRASES: usize = 64;

/// Une phrase, ou la raison pour laquelle elle manque.
type Phrase = Result<String, &'static str>;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    /// Micro confirmé par le serveur de son.
    open: AtomicBool,
    last_voice: Mutex<Option<Instant>>,
}

pub(crate) struct Dictation {
    shared: Arc<Shared>,
    phrases: Receiver<Phrase>,
    worker: Option<JoinHandle<Result<(), &'static str>>>,
}

impl Dictation {
    pub fn start(config: Config) -> Self {
        let shared = Arc::new(Shared::default());
        let (send, phrases) = mpsc::sync_channel(PHRASES);
        let state = shared.clone();
        crate::log::info("dictee.demande", &[]);
        let worker = thread::spawn(move || {
            let result = run(&state, Whisper::new(config), &send);
            match result {
                Ok(()) => crate::log::info("dictee.finie", &[]),
                Err(reason) => crate::log::warn("dictee.arretee", &[("cause", reason.into())]),
            }
            result
        });
        Self {
            shared,
            phrases,
            worker: Some(worker),
        }
    }

    /// Ferme le micro. La dernière phrase arrive encore ensuite.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }

    pub fn stopping(&self) -> bool {
        self.shared.stop.load(Ordering::SeqCst)
    }

    /// Le micro écoute vraiment : ouverture confirmée, pas encore fermé.
    pub fn listening(&self) -> bool {
        self.shared.open.load(Ordering::SeqCst) && !self.stopping()
    }

    /// De la parole vient d'être entendue.
    pub fn hearing(&self) -> bool {
        self.listening()
            && crate::sync::lock(&self.shared.last_voice)
                .is_some_and(|at| at.elapsed() < Duration::from_millis(400))
    }

    pub fn next(&self) -> Option<Phrase> {
        self.phrases.try_recv().ok()
    }

    /// Fin du travail, `None` tant qu'il continue. À lire avant les dernières phrases.
    pub fn finished(&mut self) -> Option<Result<(), &'static str>> {
        self.worker.take_if(|w| w.is_finished()).map(|w| {
            w.join()
                .unwrap_or(Err(t!("Dictée interrompue.", "Dictation interrupted.")))
        })
    }

    /// Sans micro ni moteur : les phrases viennent du canal rendu, sa fermeture finit la dictée.
    #[cfg(test)]
    pub fn simulated() -> (Self, SyncSender<Phrase>) {
        let (inject, source) = mpsc::sync_channel::<Phrase>(PHRASES);
        let (send, phrases) = mpsc::sync_channel(PHRASES);
        let shared = Arc::new(Shared::default());
        shared.open.store(true, Ordering::SeqCst);
        let worker = thread::spawn(move || {
            while let Ok(phrase) = source.recv() {
                if send.send(phrase).is_err() {
                    break;
                }
            }
            Ok(())
        });
        let dictation = Self {
            shared,
            phrases,
            worker: Some(worker),
        };
        (dictation, inject)
    }
}

impl Drop for Dictation {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run<D: Decoder + Send>(
    shared: &Shared,
    decoder: D,
    send: &SyncSender<Phrase>,
) -> Result<(), &'static str> {
    let session = Session::watch()?;
    let inventory = sources::probe()
        .map_err(|_| t!("Serveur audio indisponible.", "Audio server unavailable."))?;
    let source = inventory
        .sources
        .iter()
        .find(|s| s.kind == Kind::Microphone && inventory.is_default(s))
        .ok_or(t!(
            "Aucun micro par défaut. Choisissez-en un dans les réglages du système.",
            "No default microphone. Choose one in the system settings."
        ))?;
    session.check()?;
    if shared.stop.load(Ordering::SeqCst) {
        return Ok(());
    }
    let channels = source.channels();
    let (stream, raw, log) = parec::Stream::open(&source.name, channels)
        .map_err(|_| t!("Impossible de lancer parec.", "Could not start parec."))?;
    let (mut input, converter) = pcm::queue(parec::SAMPLE_RATE as usize, channels, pcm::CAPACITY)
        .ok_or(t!(
        "Format du micro non pris en charge.",
        "Microphone format not supported."
    ))?;
    let (blocks, inbox) = backlog::backlog();
    thread::scope(|scope| {
        let (events, received) = mpsc::sync_channel(4);
        scope.spawn(move || transcribe(&Mutex::new(decoder), inbox, send));
        scope.spawn(move || {
            // Un bloc perdu laisse un trou de séquence : le découpeur termine la phrase.
            for block in converter.flatten() {
                if backlog::is_speech(&block.pcm) {
                    *crate::sync::lock(&shared.last_voice) = Some(Instant::now());
                }
                if blocks.push(block) == Err(backlog::Refused::Closed) {
                    break;
                }
            }
        });
        let audio = events.clone();
        scope.spawn(move || {
            parec::read_blocks(raw, channels, |block| {
                if shared.stop.load(Ordering::SeqCst) {
                    return false;
                }
                // Rien n'est gardé avant que la source ouverte soit confirmée.
                if shared.open.load(Ordering::SeqCst) {
                    let _ = input.push(Instant::now(), Some(block));
                }
                true
            });
            let _ = audio.send(Err(t!("Micro interrompu.", "Microphone interrupted.")));
        });
        scope.spawn(move || {
            for line in BufReader::new(log).lines().map_while(Result::ok) {
                if let Some(event) = parec::diagnostic(&line, &source.name, source.index)
                    && (events.send(event).is_err() || event.is_err())
                {
                    return;
                }
            }
        });
        let result = (|| {
            let started = Instant::now();
            let mut watch = graph::Watch::new();
            loop {
                if shared.stop.load(Ordering::SeqCst) {
                    return Ok(());
                }
                session.check()?;
                if let Some(inventory) = watch.inventory()
                    && let Some(problem) = graph::fault(source, &inventory?)
                {
                    return Err(problem);
                }
                match received.recv_timeout(Duration::from_millis(20)) {
                    Ok(event) => {
                        // L'arrêt demandé ferme aussi le flux : ce n'est pas une panne.
                        if shared.stop.load(Ordering::SeqCst) {
                            return Ok(());
                        }
                        event?;
                        shared.open.store(true, Ordering::SeqCst);
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(t!("Micro interrompu.", "Microphone interrupted."));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
                let open = shared.open.load(Ordering::SeqCst);
                if !open && started.elapsed() > Duration::from_secs(5) {
                    return Err(t!(
                        "Le micro n’a pas répondu.",
                        "The microphone did not respond."
                    ));
                }
                let heard = crate::sync::lock(&shared.last_voice).unwrap_or(started);
                if heard.elapsed() > SILENCE {
                    return Ok(());
                }
            }
        })();
        // Fermer le micro avant d'attendre la dernière phrase.
        shared.stop.store(true, Ordering::SeqCst);
        drop(received);
        drop(stream);
        result
    })
}

/// Transcrit jusqu'à la fermeture du micro, dernière phrase comprise.
fn transcribe<D: Decoder>(
    decoder: &Mutex<D>,
    blocks: impl Iterator<Item = pcm::Block>,
    send: &SyncSender<Phrase>,
) {
    let session = SessionId::new("dictee").expect("non vide");
    let mut stream = Stream::new(
        decoder,
        session,
        "dictee".into(),
        Track::Microphone,
        Instant::now(),
    );
    let deliver = |result: Result<Option<crate::speech::Final>, &'static str>| match result {
        Ok(Some(item)) => send.send(Ok(item.segment.text)).is_ok(),
        Ok(None) => true,
        Err(reason) => send.send(Err(reason)).is_ok(),
    };
    for block in blocks {
        let result = stream.push(block);
        if !deliver(result) {
            return;
        }
    }
    deliver(stream.finish());
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Numbered(usize);

    impl Decoder for Numbered {
        fn decode(&mut self, _: &[i16]) -> Result<String, &'static str> {
            self.0 += 1;
            match self.0 {
                // Deux échecs de suite : la reprise du découpeur échoue aussi.
                2 | 3 => Err("panne"),
                n => Ok(format!("Phrase {n}.")),
            }
        }
    }

    #[test]
    fn une_phrase_par_silence_la_derniere_a_l_arret_et_une_panne_signalee() {
        let origin = Instant::now();
        let mut sequence = 0;
        let mut blocks = Vec::new();
        let mut add = |amplitude: i16, count: usize| {
            for _ in 0..count {
                let start = origin + pcm::PERIOD * sequence as u32;
                blocks.push(pcm::Block {
                    stamp: pcm::Stamp {
                        sequence,
                        start,
                        received: start + pcm::PERIOD,
                    },
                    pcm: [amplitude; pcm::FRAMES],
                    peak: 0.1,
                });
                sequence += 1;
            }
        };
        add(0, 30);
        for _ in 0..2 {
            add(3000, 30);
            add(0, 40);
        }
        // Un clic bref, puis une phrase coupée par l'arrêt.
        add(3000, 3);
        add(0, 40);
        add(3000, 30);
        let (send, received) = mpsc::sync_channel(8);
        transcribe(&Mutex::new(Numbered(0)), blocks.into_iter(), &send);
        drop(send);
        let phrases: Vec<_> = received.iter().collect();
        assert_eq!(
            phrases,
            [
                Ok("Phrase 1.".to_owned()),
                Err("panne"),
                Ok("Phrase 4.".to_owned())
            ]
        );
    }
}
