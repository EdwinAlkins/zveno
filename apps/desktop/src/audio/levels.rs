//! Essai local et temporaire de deux flux. Seuls les niveaux sortent des lecteurs.
use super::frames::Track::{self, Microphone, Monitor};
use super::inventory;
use std::io::{self, BufRead, BufReader, Read};
use std::process::Command;
use std::sync::mpsc::{self, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use zveno::capture::parec::{self, FRAMES_PER_BLOCK, SAMPLE_RATE, Stream};

#[derive(Debug, PartialEq, Eq)]
struct Source {
    id: u32,
    name: String,
}

fn select(report: &str, key: &str, track: Track) -> Result<Source, String> {
    let source = report
        .lines()
        .find_map(|line| {
            let mut fields = line.split_whitespace();
            let id = fields.next()?;
            let name = fields.next()?;
            if key != id && key != name {
                return None;
            }
            Some(Source {
                id: id.parse().ok()?,
                name: name.to_owned(),
            })
        })
        .ok_or_else(|| format!("{track:?} introuvable. Relancer la commande list."))?;
    if source.name.ends_with(".monitor") != (track == Monitor) {
        return Err("Indiquer d'abord le micro, puis le moniteur de sortie (.monitor).".into());
    }
    Ok(source)
}

fn default_name(command: &str) -> Result<String, String> {
    let result = Command::new("pactl")
        .arg(command)
        .output()
        .map_err(|e| e.to_string())?;
    let name = String::from_utf8_lossy(&result.stdout).trim().to_owned();
    if !result.status.success() || name.is_empty() {
        return Err(format!(
            "Échec de pactl {command}. Choisir les deux sources avec list."
        ));
    }
    Ok(name)
}

fn resolve(args: &[String]) -> Result<[Source; 2], String> {
    let report = inventory()?;
    let (mic, monitor) = match args {
        [] => (
            default_name("get-default-source")?,
            format!("{}.monitor", default_name("get-default-sink")?),
        ),
        [mic, monitor] => (mic.clone(), monitor.clone()),
        _ => return Err("Usage — levels [MICRO MONITEUR]".into()),
    };
    Ok([
        select(&report, &mic, Microphone)?,
        select(&report, &monitor, Monitor)?,
    ])
}

enum Event {
    Connected(Track),
    Level(Track, Instant, f32),
    Fail(Track, &'static str),
    Stop(&'static str),
}

// Le format texte de parec est propre à ce banc. Ne pas continuer si la cible est incertaine.
fn diagnostic(line: &str, expected: &Source, track: Track) -> Option<Event> {
    parec::diagnostic(line, &expected.name, expected.id).map(|result| match result {
        Ok(()) => Event::Connected(track),
        Err(reason) => Event::Fail(track, reason),
    })
}

fn read_levels(reader: impl Read, track: Track, tx: SyncSender<Event>) {
    parec::read_blocks(reader, track.channels(), |buffer| {
        let received = Instant::now();
        let Some(peak) = parec::peak(buffer) else {
            let _ = tx.send(Event::Fail(track, "échantillon PCM invalide"));
            return false;
        };
        tx.send(Event::Level(track, received, peak)).is_ok()
    });
    let _ = tx.send(Event::Fail(track, "flux interrompu ou source indisponible"));
}

fn open(track: Track, source: Source, tx: SyncSender<Event>) -> Result<Stream, String> {
    let (stream, pcm, log) = Stream::open(&source.name, track.channels())
        .map_err(|e| format!("Impossible de démarrer parec pour {track:?} — {e}"))?;
    let levels = tx.clone();
    thread::spawn(move || read_levels(pcm, track, levels));
    thread::spawn(move || {
        for line in BufReader::new(log).lines().map_while(Result::ok) {
            if let Some(event) = diagnostic(&line, &source, track)
                && tx.send(event).is_err()
            {
                break;
            }
        }
    });
    Ok(stream)
}

#[derive(Default)]
struct Meter {
    connected: bool,
    first_block: Option<Instant>,
    frames: u64,
    peak: Option<f32>,
}

impl Meter {
    fn observe(&mut self, received: Instant, peak: f32) {
        self.first_block.get_or_insert(received);
        self.frames += FRAMES_PER_BLOCK as u64;
        self.peak = Some(peak.max(self.peak.unwrap_or_default()));
    }

    fn received_ms(&self) -> i64 {
        (self.frames * 1000 / SAMPLE_RATE) as i64
    }

    fn report(&mut self) -> String {
        match self.peak.take() {
            None => "en attente".into(),
            Some(0.0) => "silence".into(),
            Some(peak) => format!("{:.1} dBFS", 20.0 * peak.log10()),
        }
    }
}

fn measure([mic, monitor]: [Source; 2]) -> Result<&'static str, String> {
    let (tx, rx) = mpsc::sync_channel(32);
    let start = Instant::now();
    let _mic = open(Microphone, mic, tx.clone())?;
    let _monitor = open(Monitor, monitor, tx.clone())?;
    thread::spawn(move || {
        let reason = match io::stdin().read_line(&mut String::new()) {
            Ok(0) | Err(_) => "entrée du terminal fermée",
            Ok(_) => "arrêt manuel",
        };
        let _ = tx.send(Event::Stop(reason));
    });

    let mut mic = Meter::default();
    let mut output = Meter::default();
    let mut tick = 1;
    let mut reason = "limite de 12 s atteinte";
    println!("Mesure en cours · Entrée pour arrêter · arrêt automatique après 12 s");
    println!("→ 1/3 · Parle maintenant, lecture en pause.");
    while tick <= 12 {
        let deadline = start + Duration::from_secs(tick);
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Event::Stop(request)) => {
                reason = request;
                break;
            }
            Ok(Event::Fail(track, message)) => return Err(format!("{track:?} — {message}")),
            Ok(Event::Connected(track)) => match track {
                Microphone => mic.connected = true,
                Monitor => output.connected = true,
            },
            Ok(Event::Level(track, received, peak)) => {
                let meter = match track {
                    Microphone => &mut mic,
                    Monitor => &mut output,
                };
                meter.observe(received, peak);
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("Lecteurs arrêtés.".into()),
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
        if Instant::now() >= deadline {
            if mic.connected && output.connected {
                println!(
                    "{tick:2} s · micro {:>11} · sortie {:>11} · cumul micro − sortie {:+} ms",
                    mic.report(),
                    output.report(),
                    mic.received_ms() - output.received_ms()
                );
            } else if tick >= 3 {
                return Err(
                    "Impossible de confirmer les deux cibles dans les messages de parec.".into(),
                );
            }
            match tick {
                4 => {
                    println!("→ 2/3 · Arrête de parler et lance la lecture sur la sortie choisie.")
                }
                8 => println!("→ 3/3 · Mets la lecture en pause et garde le silence."),
                _ => {}
            }
            tick += 1;
        }
    }
    let (Some(first_mic), Some(first_output)) = (mic.first_block, output.first_block) else {
        return Err("Mesure incomplète sur au moins une des deux pistes.".into());
    };
    if !mic.connected || !output.connected {
        return Err("Sources non confirmées avant l'arrêt.".into());
    }
    println!(
        "Premier bloc reçu depuis le lancement · micro {} ms · sortie {} ms",
        first_mic.duration_since(start).as_millis(),
        first_output.duration_since(start).as_millis()
    );
    println!(
        "Trames reçues · micro {} · sortie {}",
        mic.frames, output.frames
    );
    Ok(reason)
}

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let targets = resolve(args)?;
    println!("Micro  {} · {}", targets[0].id, targets[0].name);
    println!("Sortie {} · {}", targets[1].id, targets[1].name);
    println!(
        "Vérifie la sortie utilisée par le lecteur. Les haut-parleurs peuvent être repris par le micro."
    );
    println!("Test de niveaux pendant 12 s. Le micro et TOUS les sons de cette sortie seront lus.");
    println!("Aucun fichier audio, aucune transmission externe. Tester hors réunion.");
    println!(
        "Prépare une vidéo en pause et coupe les autres lectures. Suis les trois consignes de 4 s."
    );
    println!("Taper oui puis Entrée pour démarrer, sinon Entrée pour annuler.");
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|e| e.to_string())?;
    if answer.trim() != "oui" {
        println!("Test annulé.");
        return Ok(());
    }
    if resolve(args)? != targets {
        return Err("Les sources ont changé. Relancer le test pour les confirmer.".into());
    }
    let reason = measure(targets)?;
    println!("Mesure arrêtée · {reason}.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "60\talsa_input.mic\tPipeWire s32le 2ch 48000Hz SUSPENDED\n\
                        2338\tbluez_output.demo.monitor\tPipeWire float32le 2ch 48000Hz RUNNING\n";

    #[test]
    fn accepts_exact_pulse_ids_or_names_but_not_sink_ids_or_reversed_roles() {
        assert_eq!(
            select(LIST, "60", Microphone).unwrap().name,
            "alsa_input.mic"
        );
        assert_eq!(
            select(LIST, "bluez_output.demo.monitor", Monitor)
                .unwrap()
                .id,
            2338
        );
        assert!(select(LIST, "90", Monitor).is_err());
        assert!(select(LIST, "60", Monitor).is_err());
        assert!(select(LIST, "2338", Microphone).is_err());
    }

    #[test]
    fn detects_unexpected_device_and_rerouting() {
        let expected = select(LIST, "60", Microphone).unwrap();
        let event = |line| diagnostic(line, &expected, Microphone);
        assert!(matches!(
            event("Connected to device alsa_input.mic (index: 60, suspended: no)."),
            Some(Event::Connected(Microphone))
        ));
        assert!(matches!(
            event("Connected to device alsa_input.mic (index: 601, suspended: no)."),
            Some(Event::Fail(..))
        ));
        assert!(matches!(
            event("Stream moved to device other (61, not suspended)."),
            Some(Event::Fail(..))
        ));
        assert!(matches!(event("Stream overrun."), Some(Event::Fail(..))));
    }

    #[test]
    fn reads_stereo_peak_across_channels_and_flags_eof() {
        let (tx, rx) = mpsc::sync_channel(2);
        let mut pcm = vec![0_u8; FRAMES_PER_BLOCK * 8];
        pcm[4..8].copy_from_slice(&(-0.75_f32).to_le_bytes());
        read_levels(&pcm[..], Monitor, tx);
        assert!(matches!(rx.try_recv(), Ok(Event::Level(Monitor, _, 0.75))));
        assert!(matches!(rx.try_recv(), Ok(Event::Fail(Monitor, _))));
    }

    #[test]
    fn missing_data_is_not_silence() {
        let mut meter = Meter {
            peak: Some(0.5),
            ..Meter::default()
        };
        assert_eq!(meter.report(), "-6.0 dBFS");
        assert_eq!(meter.report(), "en attente");
        meter.peak = Some(0.0);
        assert_eq!(meter.report(), "silence");
    }

    #[test]
    fn first_arrival_and_frame_counts_survive_each_peak_report() {
        let start = Instant::now();
        let mut mic = Meter::default();
        let mut output = Meter::default();
        for i in 0..50 {
            let t = start + Duration::from_millis(i * 20);
            output.observe(t, 0.25);
            if i >= 23 {
                mic.observe(t, 0.5);
            }
        }
        assert_eq!(mic.received_ms() - output.received_ms(), -460);
        mic.report();
        output.report();
        let next = start + Duration::from_secs(1);
        mic.observe(next, 0.5);
        output.observe(next, 0.25);
        assert_eq!(mic.first_block, Some(start + Duration::from_millis(460)));
        assert_eq!(mic.received_ms() - output.received_ms(), -460);
    }
}
