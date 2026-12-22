//! B05 · Repérer qu'une autre application (visio, navigateur) ouvre le micro, pour proposer
//! de préparer une note. La détection lit seulement la liste des flux d'enregistrement du
//! serveur de son (`pactl list source-outputs`) : elle n'ouvre aucun flux et ne démarre rien.
use carnet_core::{t, tf};
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

/// Intervalle entre deux lectures de la liste des flux.
pub const POLL: Duration = Duration::from_secs(5);

/// Programmes du carnet lui-même, jamais signalés.
const OWN: [&str; 3] = ["parec", "zveno", "edwin-granola"];

/// Applications qui enregistrent depuis une vraie source (pas un moniteur), hors carnet.
pub fn recording_apps(json: &[u8]) -> Vec<String> {
    let Ok(serde_json::Value::Array(outputs)) = serde_json::from_slice(json) else {
        return Vec::new();
    };
    let mut apps: Vec<String> = outputs
        .iter()
        .filter(|o| o["corked"] != serde_json::Value::Bool(true))
        .filter_map(|o| {
            let p = &o["properties"];
            if p["stream.monitor"] == "true" || p["media.class"] == "Stream/Input/Monitor" {
                return None;
            }
            let binary = p["application.process.binary"].as_str().unwrap_or_default();
            let name = p["application.name"]
                .as_str()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or(binary)
                .trim()
                .to_owned();
            let own = OWN
                .iter()
                .any(|o| binary.eq_ignore_ascii_case(o) || name.to_lowercase().contains(o));
            (!own && !name.is_empty()).then_some(name)
        })
        .collect();
    apps.sort();
    apps.dedup();
    apps
}

/// Mémoire des applications déjà signalées : une proposition par apparition.
#[derive(Default)]
pub struct Detector {
    seen: HashSet<String>,
}

impl Detector {
    /// Renvoie les applications nouvelles à signaler. Rien pendant une capture du carnet.
    pub fn update(&mut self, apps: &[String], capturing: bool) -> Vec<String> {
        let current: HashSet<String> = apps.iter().cloned().collect();
        let fresh = if capturing {
            Vec::new()
        } else {
            apps.iter()
                .filter(|a| !self.seen.contains(*a))
                .cloned()
                .collect()
        };
        // Pendant une capture, les applications présentes sont tenues pour connues.
        self.seen = current;
        fresh
    }
}

/// Surveillance en arrière-plan. `capturing` est tenu à jour par l'interface.
pub struct Watcher {
    pub capturing: Arc<AtomicBool>,
    pub found: Receiver<String>,
}

impl Watcher {
    pub fn start(notify: impl Fn() + Send + 'static) -> Self {
        let capturing = Arc::new(AtomicBool::new(false));
        let (tx, found) = channel();
        let flag = capturing.clone();
        let _ = std::thread::Builder::new()
            .name("visio".into())
            .spawn(move || run(flag, tx, notify));
        Self { capturing, found }
    }
}

fn run(capturing: Arc<AtomicBool>, tx: Sender<String>, notify: impl Fn()) {
    let mut detector = Detector::default();
    loop {
        if let Ok(json) = super::sources::pactl(&["list", "source-outputs"]) {
            let apps = recording_apps(&json);
            for app in detector.update(&apps, capturing.load(Ordering::Relaxed)) {
                crate::notify::desktop(
                    tf!("{app} utilise le micro", "{app} is using the microphone"),
                    t!("Une réunion commence ? Ouvrez Zveno pour préparer une note. Rien n'est enregistré sans votre accord.", "Meeting starting? Open Zveno to prepare a note. Nothing is recorded without your consent.").into(),
                    "audio-input-microphone-symbolic",
                );
                if tx.send(app).is_err() {
                    return;
                }
                notify();
            }
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"[
      {"index":1,"corked":false,"properties":{"application.name":"Firefox","application.process.binary":"firefox","media.class":"Stream/Input/Audio"}},
      {"index":2,"corked":false,"properties":{"application.name":"parec","application.process.binary":"parec","media.class":"Stream/Input/Audio"}},
      {"index":3,"corked":false,"properties":{"application.name":"Firefox","application.process.binary":"firefox","stream.monitor":"true"}},
      {"index":4,"corked":true,"properties":{"application.name":"Zoom","application.process.binary":"zoom"}},
      {"index":5,"corked":false,"properties":{"application.process.binary":"teams-for-linux"}}
    ]"#;

    #[test]
    fn applications_qui_enregistrent_hors_carnet_et_moniteurs() {
        assert_eq!(
            recording_apps(LIST.as_bytes()),
            ["Firefox", "teams-for-linux"]
        );
        assert!(recording_apps(b"[]").is_empty());
        assert!(recording_apps(b"pas du json").is_empty());
    }

    #[test]
    fn une_proposition_par_apparition_et_aucune_pendant_la_capture() {
        let mut d = Detector::default();
        let zoom = vec!["Zoom".to_owned()];
        assert_eq!(d.update(&zoom, false), zoom);
        assert!(d.update(&zoom, false).is_empty());
        assert!(d.update(&[], false).is_empty());
        assert_eq!(d.update(&zoom, false), zoom);
        // Visio ouverte pendant une capture du carnet : rien, ni après la capture.
        let mut d = Detector::default();
        assert!(d.update(&zoom, true).is_empty());
        assert!(d.update(&zoom, false).is_empty());
    }
}
