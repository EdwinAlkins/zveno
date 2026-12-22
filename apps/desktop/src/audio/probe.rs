//! Banc P02 isolé du lancement normal du carnet. Seule la commande levels peut ouvrir les deux flux.
mod frames;
mod levels;

use frames::{Capture, Fragment, Track};
use std::io;
use std::process::{Command, ExitCode, Output};

fn simulate() -> Result<(), String> {
    use Fragment::{Hole, Samples};
    use Track::{Microphone, Monitor};

    let mut capture = Capture::default();
    println!("Simulation à 48 kHz · aucune capture matérielle");
    for (track, fragment) in [
        (Microphone, Samples(&[0.25, -0.25, 0.25])),
        (Monitor, Samples(&[0.5, 0.75, -0.5, -0.75])),
        (Monitor, Hole { bytes: 24 }),
        (Microphone, Samples(&[0.0, 0.0])),
        (Monitor, Samples(&[0.5, 0.75])),
    ] {
        let block = capture
            .accept(track, fragment)
            .map_err(|e| format!("{e:?}"))?;
        let kind = match block.fragment {
            Samples(data) if data.iter().all(|&s| s == 0.0) => "silence",
            Samples(_) => "signal",
            Hole { .. } => "trou du pilote",
        };
        println!(
            "{:?} · début {} · {} trame(s) · {kind}",
            block.track, block.first_frame, block.frame_count
        );
    }
    capture.stop();
    Ok(())
}

fn source_report(result: io::Result<Output>) -> Result<String, String> {
    let output = result.map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => {
            "pactl introuvable. L'inventaire nécessite les outils PulseAudio.".to_owned()
        }
        _ => format!("Impossible de lancer pactl — {e}"),
    })?;
    if !output.status.success() {
        return Err(format!(
            "Inventaire PulseAudio impossible ({}). Vérifier pipewire-pulse et l'accès à la session.",
            output.status
        ));
    }
    let sources = String::from_utf8_lossy(&output.stdout);
    if sources.trim().is_empty() {
        return Err("Le serveur PulseAudio ne présente aucune source.".to_owned());
    }
    Ok(sources.into_owned())
}

fn inventory() -> Result<String, String> {
    source_report(
        Command::new("pactl")
            .args(["list", "short", "sources"])
            .output(),
    )
}

/// A01 · inventaire structuré, revérification d'une préférence, alertes. N'ouvre aucun flux.
fn sources(args: &[String]) -> Result<(), String> {
    use zveno::capture::sources::{
        Inventory, InventoryError, Kind, Preference, Resolution, monitor_scope, probe, resolve,
        warnings,
    };
    let inventory: Inventory = probe().map_err(|e| match e {
        InventoryError::ServiceUnavailable => {
            "Serveur audio injoignable : aucune source choisie, rien n'est ouvert.".to_owned()
        }
        InventoryError::Malformed => {
            "Réponse de pactl illisible : aucune source choisie.".to_owned()
        }
    })?;
    println!("Serveur · {}", inventory.server);
    for s in &inventory.sources {
        // Astérisque : micro par défaut, ou moniteur de la sortie par défaut.
        let default = match &s.kind {
            Kind::Microphone => inventory.default_source.as_ref() == Some(&s.name),
            Kind::Monitor { sink } => inventory.default_sink.as_ref() == Some(sink),
        };
        println!(
            "{} {:?} · {} · {}{}",
            if default { "*" } else { " " },
            s.kind,
            s.description,
            s.name,
            s.bus
                .as_deref()
                .map(|b| format!(" · {b}"))
                .unwrap_or_default()
        );
    }
    // Préférences fictives passées en argument : NOM_MICRO "DESCRIPTION" NOM_MONITEUR "DESCRIPTION".
    if let [mic, mic_desc, mon, mon_desc] = args {
        for (name, description, monitor) in [(mic, mic_desc, false), (mon, mon_desc, true)] {
            let preference = Preference {
                name: name.clone(),
                description: description.clone(),
                monitor,
            };
            match resolve(&preference, &inventory) {
                Resolution::Confirmed(source) => {
                    println!("Confirmé · {}", source.description);
                    if let Some(scope) = monitor_scope(source) {
                        println!("Portée · {scope}");
                    }
                    for warning in warnings(&inventory, source).into_iter().filter(|_| monitor) {
                        println!("Alerte · {warning:?}");
                    }
                }
                Resolution::Changed { current, previous } => println!(
                    "À confirmer · {} était « {} », c'est maintenant « {} »",
                    previous.name, previous.description, current.description
                ),
                Resolution::Missing {
                    previous,
                    candidates,
                } => println!(
                    "Disparu · « {} ». Choisir parmi : {}",
                    previous.description,
                    candidates
                        .iter()
                        .map(|c| c.description.as_str())
                        .collect::<Vec<_>>()
                        .join(" | ")
                ),
            }
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let result = match args.next().as_deref() {
        Some("simulate") => simulate(),
        Some("list") => inventory().map(|report| print!("{report}")),
        Some("sources") => sources(&args.collect::<Vec<_>>()),
        Some("levels") => levels::run(&args.collect::<Vec<_>>()),
        _ => Err(
            "Usage — cargo run --example audio_probe -- simulate|list|sources [préférences]|levels [MICRO MONITEUR]"
                .to_owned(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn response(code: i32, stdout: &[u8]) -> io::Result<Output> {
        Ok(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.to_vec(),
            stderr: vec![],
        })
    }

    #[test]
    fn distinguishes_missing_tool_unavailable_service_and_no_sources() {
        let missing = source_report(Err(io::ErrorKind::NotFound.into())).unwrap_err();
        let unavailable = source_report(response(1, b"partial data")).unwrap_err();
        let empty = source_report(response(0, b"\n")).unwrap_err();
        assert!(missing.contains("pactl introuvable"));
        assert!(unavailable.contains("pipewire-pulse"));
        assert!(empty.contains("aucune source"));
    }

    #[test]
    fn both_source_names_are_preserved() {
        let sources = "1\ttest_mic\n2\ttest_output.monitor\n";
        assert_eq!(
            source_report(response(0, sources.as_bytes())).unwrap(),
            sources
        );
    }
}
