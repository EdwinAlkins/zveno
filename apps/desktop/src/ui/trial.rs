//! A05 · Essai long automatisé, autorisé par le porteur le 19 décembre 2026.
//!
//! Activé seulement par `--essai-a05` sur un dossier jetable : le carnet ouvre une note
//! « Essai A05 », prend le micro et le moniteur par défaut, transcrit les deux pistes, puis
//! s'arrête quand le fichier `arreter` apparaît dans le dossier. Le bilan par piste est écrit
//! dans `bilan-carnet.json` du même dossier. Aucun audio n'est écrit.
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::Carnet;
use carnet_core::capture::Phase;
use eframe::egui;

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Step {
    Open,
    Choose,
    Running,
    Stopping,
    Done,
}

pub struct Trial {
    dir: PathBuf,
    /// Dernier état journalisé, pour ne signaler que les changements.
    seen: String,
    step: Step,
    since: Instant,
}

impl Trial {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            seen: String::new(),
            step: Step::Open,
            since: Instant::now(),
        }
    }

    pub fn done(&self) -> bool {
        self.step == Step::Done
    }
}

impl Carnet {
    /// Avance l'essai d'un pas ; renvoie vrai quand le bilan est écrit.
    pub fn drive_trial(&mut self, trial: &mut Trial, ctx: &egui::Context) -> bool {
        ctx.request_repaint_after(Duration::from_millis(200));
        let status = self.recorder.status();
        let state = format!(
            "{:?} · {:?} · prompt {}",
            status.phase, status.reason, self.capture_prompt
        );
        if state != trial.seen {
            eprintln!("A05 · état {state}");
            trial.seen = state;
        }
        match trial.step {
            Step::Open => {
                self.prepare_note(Some("Essai A05".into()));
                trial.step = Step::Choose;
                trial.since = Instant::now();
            }
            Step::Choose => {
                self.setup.poll_inventory();
                if let Some(selection) = self.setup.selection() {
                    if self.setup.config.is_none() {
                        eprintln!(
                            "A05 · modèle de transcription absent (CARNET_WHISPER, CARNET_MODELE)"
                        );
                        std::process::exit(3);
                    }
                    eprintln!(
                        "A05 · micro {} · sortie {}",
                        selection.mic.name, selection.monitor.name
                    );
                    self.start_capture(selection, false);
                    trial.step = Step::Running;
                    trial.since = Instant::now();
                } else if trial.since.elapsed() > Duration::from_secs(20) {
                    eprintln!("A05 · sources introuvables");
                    std::process::exit(3);
                }
            }
            Step::Running => {
                if status.phase == Phase::Idle && trial.since.elapsed() > Duration::from_secs(5) {
                    eprintln!("A05 · capture arrêtée d'elle-même : {:?}", status.reason);
                    trial.step = Step::Stopping;
                } else if trial.dir.join("arreter").exists() {
                    self.recorder.stop(true);
                    trial.step = Step::Stopping;
                }
            }
            Step::Stopping => {
                if status.phase == Phase::Idle
                    && !self.recorder.draining()
                    && self.capture_session.is_none()
                {
                    let report = report(&status);
                    let _ = std::fs::write(trial.dir.join("bilan-carnet.json"), &report);
                    println!("{report}");
                    trial.step = Step::Done;
                    return true;
                }
            }
            Step::Done => return true,
        }
        false
    }
}

fn ms(d: Option<Duration>) -> serde_json::Value {
    d.map_or(serde_json::Value::Null, |d| (d.as_millis() as u64).into())
}

fn report(status: &crate::capture::Status) -> String {
    let tracks: Vec<serde_json::Value> = ["micro", "sortie"]
        .iter()
        .zip(&status.totals)
        .map(|(name, t)| {
            serde_json::json!({
                "piste": name,
                "recu_ms": t.received * 20,
                "ecart_ms": (t.received * 20) as i128 - status.elapsed.as_millis() as i128,
                "converti_ms": t.converted * 20,
                "perdu_ms": t.lost * 20,
                "max_a_convertir_ms": t.max_pending * 20,
                "max_a_transcrire_ms": t.max_speech_pending * 20,
                "silence_ecarte_ms": t.quiet_skipped * 20,
                "repli_cpu": t.cpu_fallback,
                "tampon_compact_ms": t.speech_reserved * 20,
                "parole_refusee_ms": t.speech_lost * 20,
                "echecs_decodage": t.decode_failures,
                "finals_ecartes": t.discarded_finals,
                "delai_parole_ms": ms(t.speech_delay),
                "delai_parole_max_ms": ms(t.max_speech_delay),
                "retards": t.delays,
                "pire_retard_ms": ms(t.worst_delay.map(|(_, d)| d)),
                "dernier_trou": t.last_gap.map(|(at, _)| at.as_millis() as u64),
                "interruption": t.interruption.map(|(at, why)| format!("{} ms · {why}", at.as_millis())),
                "erreur_parole": t.speech_error.map(|(at, why)| format!("{} ms · {why}", at.as_millis())),
            })
        })
        .collect();
    serde_json::json!({
        "duree_active_ms": status.elapsed.as_millis() as u64,
        "pistes": tracks,
    })
    .to_string()
}
