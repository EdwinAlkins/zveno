//! A01 · inventaire des sources audio et revérification des préférences, sans rien ouvrir.
//!
//! L'inventaire passe par `pactl --format=json` (PipeWire via le protocole PulseAudio,
//! ADR 002). Il ne démarre aucun flux : les sources restent dans leur état. Une préférence est
//! décrite par le nom et la description vus au dernier lancement. Toute différence est rendue
//! visible et demande un choix explicite : aucune substitution silencieuse.

use std::io::Read;
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

/// Délai maximal d'une interrogation du serveur audio.
pub const PACTL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Microphone,
    /// Moniteur d'une sortie : capte tout ce qui y est joué, toutes applications confondues.
    Monitor {
        sink: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    /// Éphémère, vérifié à l'ouverture du flux et jamais utilisé comme préférence.
    pub index: u32,
    pub name: String,
    pub description: String,
    pub kind: Kind,
    /// Bus déclaré (pci, usb, bluetooth…), s'il est connu.
    pub bus: Option<String>,
    pub active_port: Option<String>,
    /// Faux seulement quand le serveur déclare le port actif « non disponible » : rien n'est
    /// branché (prise HDMI vide, casque absent). Un port de disponibilité inconnue, comme les
    /// haut-parleurs internes, compte comme branché.
    pub plugged: bool,
}

impl Source {
    /// Un micro est lu en mono, le son d'une sortie en stéréo.
    pub fn channels(&self) -> usize {
        match self.kind {
            Kind::Microphone => 1,
            Kind::Monitor { .. } => 2,
        }
    }

    /// Bus en code fixe, pour le journal. Deux bus différents suivent deux horloges.
    pub fn bus_code(&self) -> &'static str {
        match self.bus.as_deref() {
            Some("pci") => "pci",
            Some("usb") => "usb",
            Some("bluetooth") => "bluetooth",
            Some(_) => "autre",
            None => "inconnu",
        }
    }

    /// Sortie qui se déclare comme un casque ou des écouteurs, d'après son port. Dans le doute,
    /// faux.
    pub fn on_ears(&self) -> bool {
        let port = self.active_port.as_ref().unwrap_or(&self.name);
        let port = port.to_lowercase();
        ["headphone", "headset", "earphone"]
            .iter()
            .any(|word| port.contains(word))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inventory {
    pub server: String,
    pub sources: Vec<Source>,
    pub default_source: Option<String>,
    pub default_sink: Option<String>,
}

impl Inventory {
    /// Micro par défaut, ou moniteur de la sortie par défaut du système.
    pub fn is_default(&self, source: &Source) -> bool {
        match &source.kind {
            Kind::Microphone => self.default_source.as_ref() == Some(&source.name),
            Kind::Monitor { sink } => self.default_sink.as_ref() == Some(sink),
        }
    }

    /// Micros (`monitor` faux) ou moniteurs, branchés d'abord. Un appareil par défaut compte
    /// toujours comme branché, même si le serveur le dit indisponible.
    pub fn listed(&self, monitor: bool) -> (Vec<&Source>, Vec<&Source>) {
        self.sources
            .iter()
            .filter(|s| matches!(s.kind, Kind::Monitor { .. }) == monitor)
            .partition(|s| s.plugged || self.is_default(s))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum InventoryError {
    /// pactl absent, serveur injoignable ou délai dépassé : aucun inventaire.
    ServiceUnavailable,
    /// Réponse illisible : ne rien supposer sur les sources.
    Malformed,
}

#[derive(Deserialize)]
struct RawInfo {
    server_name: String,
    server_version: String,
    default_source_name: Option<String>,
    default_sink_name: Option<String>,
}

#[derive(Deserialize)]
struct RawSource {
    index: u32,
    name: String,
    description: String,
    monitor_source: Option<String>,
    #[serde(default)]
    properties: std::collections::BTreeMap<String, serde_json::Value>,
    active_port: Option<String>,
    #[serde(default)]
    ports: Vec<RawPort>,
}

#[derive(Deserialize)]
struct RawPort {
    name: String,
    #[serde(default)]
    availability: String,
}

/// Construit l'inventaire depuis les sorties JSON de `pactl info` et `pactl list sources`.
pub fn parse_inventory(info: &[u8], sources: &[u8]) -> Result<Inventory, InventoryError> {
    let info: RawInfo = serde_json::from_slice(info).map_err(|_| InventoryError::Malformed)?;
    let raw: Vec<RawSource> =
        serde_json::from_slice(sources).map_err(|_| InventoryError::Malformed)?;
    let property = |s: &RawSource, key: &str| {
        s.properties
            .get(key)
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    let mut names = std::collections::BTreeSet::new();
    let mut indices = std::collections::BTreeSet::new();
    let sources = raw
        .iter()
        .map(|s| {
            if s.name.trim().is_empty()
                || s.name.starts_with('@')
                || !names.insert(&s.name)
                || !indices.insert(s.index)
            {
                return Err(InventoryError::Malformed);
            }
            // pactl nomme `monitor_source` la sortie surveillée pour un moniteur. Un micro a une
            // valeur vide. La classe de périphérique sert de contrôle croisé.
            let monitored = s.monitor_source.as_deref().filter(|m| !m.is_empty());
            let class = property(s, "device.class");
            let kind = match (monitored, class.as_deref()) {
                (Some(sink), _) => Kind::Monitor {
                    sink: sink.to_owned(),
                },
                (None, Some("monitor")) => return Err(InventoryError::Malformed),
                (None, _) => Kind::Microphone,
            };
            Ok(Source {
                index: s.index,
                name: s.name.clone(),
                description: s.description.clone(),
                kind,
                bus: property(s, "device.bus"),
                active_port: s.active_port.clone().filter(|p| !p.is_empty()),
                plugged: !s.ports.iter().any(|port| {
                    Some(&port.name) == s.active_port.as_ref()
                        && port.availability == "not available"
                }),
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Inventory {
        server: format!("{} {}", info.server_name, info.server_version),
        sources,
        default_source: info.default_source_name.filter(|n| !n.is_empty()),
        default_sink: info.default_sink_name.filter(|n| !n.is_empty()),
    })
}

/// Interroge le serveur de la session. Ne démarre aucun flux.
pub fn probe() -> Result<Inventory, InventoryError> {
    let info = pactl(&["info"])?;
    let sources = pactl(&["list", "sources"])?;
    parse_inventory(&info, &sources)
}

pub(crate) fn pactl(args: &[&str]) -> Result<Vec<u8>, InventoryError> {
    let mut child = Command::new("pactl")
        .arg("--format=json")
        .args(args)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| InventoryError::ServiceUnavailable)?;
    // Un inventaire complet peut dépasser la capacité du tube avant la fin de pactl.
    let stdout = child
        .stdout
        .take()
        .ok_or(InventoryError::ServiceUnavailable)?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout.take(4 * 1024 * 1024).read_to_end(&mut out)?;
        Ok::<_, std::io::Error>(out)
    });
    let deadline = std::time::Instant::now() + PACTL_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) | Err(_) => return Err(InventoryError::ServiceUnavailable),
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(InventoryError::ServiceUnavailable);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    reader
        .join()
        .ok()
        .and_then(Result::ok)
        .ok_or(InventoryError::ServiceUnavailable)
}

/// Choix retenu au dernier lancement, décrit pour pouvoir être reconnu ou contesté.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preference {
    pub name: String,
    pub description: String,
    pub monitor: bool,
}

impl Preference {
    pub fn of(source: &Source) -> Self {
        Self {
            name: source.name.clone(),
            description: source.description.clone(),
            monitor: matches!(source.kind, Kind::Monitor { .. }),
        }
    }
}

/// Résultat de la revérification. Seul `Confirmed` permet de démarrer sans nouvelle question.
#[derive(Debug, PartialEq, Eq)]
pub enum Resolution<'a> {
    /// Même nom, même description, même nature.
    Confirmed(&'a Source),
    /// Même nom, mais description ou nature différente : le périphérique a pu changer.
    Changed {
        current: &'a Source,
        previous: Preference,
    },
    /// Source disparue. Candidats de même nature présentés, jamais choisis à la place.
    Missing {
        previous: Preference,
        candidates: Vec<&'a Source>,
    },
}

pub fn resolve<'a>(preference: &Preference, inventory: &'a Inventory) -> Resolution<'a> {
    let same_kind = |s: &&Source| matches!(s.kind, Kind::Monitor { .. }) == preference.monitor;
    match inventory.sources.iter().find(|s| s.name == preference.name) {
        Some(current) if current.description == preference.description && same_kind(&current) => {
            Resolution::Confirmed(current)
        }
        Some(current) => Resolution::Changed {
            current,
            previous: preference.clone(),
        },
        None => Resolution::Missing {
            previous: preference.clone(),
            candidates: inventory.sources.iter().filter(same_kind).collect(),
        },
    }
}

/// Alertes à afficher avant de démarrer, même quand les deux préférences sont confirmées.
#[derive(Debug, PartialEq, Eq)]
pub enum Warning {
    /// La sortie par défaut n'est plus celle que surveille le moniteur choisi : le son de la
    /// réunion peut partir ailleurs (casque branché ou débranché depuis le dernier lancement).
    DefaultSinkMoved { monitored: String, default: String },
    /// Plusieurs sources de même nature ont des descriptions proches : vérifier le choix.
    SimilarNames(Vec<String>),
}

pub fn warnings(inventory: &Inventory, monitor: &Source) -> Vec<Warning> {
    let mut found = Vec::new();
    if let (Kind::Monitor { sink }, Some(default)) = (&monitor.kind, &inventory.default_sink)
        && sink != default
    {
        found.push(Warning::DefaultSinkMoved {
            monitored: sink.clone(),
            default: default.clone(),
        });
    }
    let microphones: Vec<&Source> = inventory
        .sources
        .iter()
        .filter(|s| s.kind == Kind::Microphone)
        .collect();
    let similar: Vec<String> = microphones
        .iter()
        .filter(|a| {
            microphones
                .iter()
                .any(|b| a.name != b.name && similar(&a.description, &b.description))
        })
        .map(|s| s.description.clone())
        .collect();
    if !similar.is_empty() {
        found.push(Warning::SimilarNames(similar));
    }
    found
}

/// Deux descriptions qui partagent tous leurs mots sauf au plus un (« SoundWire microphones »
/// et « Headset Microphone » sur le poste de référence).
fn similar(a: &str, b: &str) -> bool {
    let words = |s: &str| -> std::collections::BTreeSet<String> {
        s.split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(|w| w.to_lowercase().trim_end_matches('s').to_owned())
            .collect()
    };
    let (a, b) = (words(a), words(b));
    let common = a.intersection(&b).count();
    common > 0 && a.len().max(b.len()) - common <= 1
}

/// Portée d'un moniteur, à montrer avant tout démarrage (F02).
pub fn monitor_scope(monitor: &Source) -> Option<String> {
    match &monitor.kind {
        Kind::Monitor { sink } => Some(zveno_core::tf!(
            "« {} » enregistre tout ce qui est joué sur la sortie {sink} : la réunion, mais aussi les notifications, la musique et les autres applications.",
            "“{}” records everything played on the {sink} output: the meeting, but also notifications, music and other applications.",
            monitor.description
        )),
        Kind::Microphone => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = r#"{"server_name":"PulseAudio (on PipeWire 1.0.5)","server_version":"15.0.0",
        "default_source_name":"alsa_input.fictif.Mic","default_sink_name":"alsa_output.fictif.Speaker"}"#;

    fn sources_json(extra: &str) -> String {
        format!(
            r#"[
          {{"index":60,"name":"alsa_output.fictif.Speaker.monitor","description":"Monitor of Speaker",
            "monitor_source":"alsa_output.fictif.Speaker","state":"SUSPENDED",
            "properties":{{"device.class":"monitor","device.bus":"pci"}},"active_port":"[Out] Speaker"}},
          {{"index":61,"name":"alsa_input.fictif.Mic","description":"SoundWire microphones",
            "monitor_source":"","state":"SUSPENDED",
            "properties":{{"device.class":"sound","device.bus":"pci"}},"active_port":"[In] Mic"}},
          {{"index":62,"name":"alsa_input.fictif.Headset","description":"Headset Microphone",
            "monitor_source":"","state":"SUSPENDED",
            "properties":{{"device.class":"sound","device.bus":"pci"}},"active_port":"[In] Headset",
            "ports":[{{"name":"[In] Headset","availability":"not available"}}]}}{extra}
        ]"#
        )
    }

    fn inventory() -> Inventory {
        parse_inventory(INFO.as_bytes(), sources_json("").as_bytes()).unwrap()
    }

    #[test]
    fn inventaire_distingue_micros_et_moniteurs() {
        let inv = inventory();
        assert_eq!(inv.server, "PulseAudio (on PipeWire 1.0.5) 15.0.0");
        assert_eq!(
            inv.sources[0].kind,
            Kind::Monitor {
                sink: "alsa_output.fictif.Speaker".into()
            }
        );
        assert_eq!(inv.sources[1].kind, Kind::Microphone);
        assert!(inv.sources[0].plugged && inv.sources[1].plugged);
        assert!(!inv.sources[2].plugged, "casque déclaré non disponible");
        assert!(!inv.sources[0].on_ears() && inv.sources[2].on_ears());
        let (plugged, unplugged) = inv.listed(false);
        assert_eq!(plugged.len(), 1);
        assert_eq!(unplugged[0].name, "alsa_input.fictif.Headset");
        assert_eq!(
            inv.default_sink.as_deref(),
            Some("alsa_output.fictif.Speaker")
        );
    }

    #[test]
    fn reponse_illisible_ou_incoherente_refusee() {
        assert_eq!(
            parse_inventory(b"{}", b"[]"),
            Err(InventoryError::Malformed)
        );
        assert_eq!(
            parse_inventory(INFO.as_bytes(), b"Connection failure"),
            Err(InventoryError::Malformed)
        );
        // Classe « monitor » sans sortie surveillée : ne pas deviner.
        let odd = r#",{"index":63,"name":"x","description":"x","monitor_source":"",
            "properties":{"device.class":"monitor"}}"#;
        assert_eq!(
            parse_inventory(INFO.as_bytes(), sources_json(odd).as_bytes()),
            Err(InventoryError::Malformed)
        );
    }

    #[test]
    fn noms_ambigus_et_cible_par_defaut_refuses() {
        for extra in [
            r#",{"index":63,"name":"@DEFAULT_SOURCE@","description":"Autre"}"#,
            r#",{"index":61,"name":"autre","description":"Autre"}"#,
            r#",{"index":63,"name":"alsa_input.fictif.Mic","description":"Autre"}"#,
        ] {
            assert_eq!(
                parse_inventory(INFO.as_bytes(), sources_json(extra).as_bytes()),
                Err(InventoryError::Malformed)
            );
        }
    }

    #[test]
    fn preference_confirmee_changee_ou_disparue_sans_substitution() {
        let inv = inventory();
        let mic = Preference::of(&inv.sources[1]);
        assert_eq!(resolve(&mic, &inv), Resolution::Confirmed(&inv.sources[1]));

        let renamed = Preference {
            description: "USB Headset".into(),
            ..mic.clone()
        };
        assert!(matches!(
            resolve(&renamed, &inv),
            Resolution::Changed { .. }
        ));

        // Même nom mais nature différente : jamais confirmé.
        let wrong_kind = Preference {
            monitor: true,
            ..mic.clone()
        };
        assert!(matches!(
            resolve(&wrong_kind, &inv),
            Resolution::Changed { .. }
        ));

        let gone = Preference {
            name: "bluez_input.fictif".into(),
            description: "Casque Bluetooth".into(),
            monitor: false,
        };
        let Resolution::Missing { candidates, .. } = resolve(&gone, &inv) else {
            panic!("cible disparue non signalée");
        };
        let names: Vec<&str> = candidates.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["alsa_input.fictif.Mic", "alsa_input.fictif.Headset"]
        );
    }

    #[test]
    fn sortie_par_defaut_deplacee_et_noms_proches_signales() {
        let mut inv = inventory();
        let monitor = inv.sources[0].clone();
        assert_eq!(
            warnings(&inv, &monitor),
            vec![Warning::SimilarNames(vec![
                "SoundWire microphones".into(),
                "Headset Microphone".into()
            ])]
        );
        inv.default_sink = Some("bluez_output.fictif".into());
        assert!(
            warnings(&inv, &monitor).contains(&Warning::DefaultSinkMoved {
                monitored: "alsa_output.fictif.Speaker".into(),
                default: "bluez_output.fictif".into(),
            })
        );
        assert!(!similar("Monitor of Speaker", "SoundWire microphones"));
    }

    #[test]
    fn portee_du_moniteur_expliquee() {
        let inv = inventory();
        let text = monitor_scope(&inv.sources[0]).unwrap();
        assert!(text.contains("alsa_output.fictif.Speaker"));
        assert!(text.contains("notifications"));
        assert_eq!(monitor_scope(&inv.sources[1]), None);
    }
}
