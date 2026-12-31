//! Langue anglaise : réponses du vrai modèle dans les quatre combinaisons réunion/réponse.
//! Le contrôle des écrans est dans le même fichier car la langue vaut pour tout le processus.
mod common;

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use zveno::inference::{
    LOCAL_DESTINATION, LocalConfig, LocalTransport, Source, SynthesisRequest, Transport,
    parse_response,
};
use zveno::mcp::install::Agent;
use zveno::storage::Store;
use zveno::ui::Zveno;
use zveno::ui::settings::{self, SettingsTab};
use zveno_core::{RevisionNumber, SegmentId, SourceRef};
use zveno_i18n::lang::{self, Lang, with};

use eframe::egui;

const FR: [&str; 8] = [
    "Bonjour à tous, on commence par la prochaine version.",
    "On a comparé les deux options hier. On décide de garder Whisper.",
    "Le budget de quinze mille euros est validé pour le premier trimestre.",
    "Alice doit prévenir les premiers utilisateurs vendredi.",
    "Marc va préparer la démonstration pour lundi.",
    "On ne sait pas encore qui assurera le support pendant les congés.",
    "Je propose qu'on en reparle la semaine prochaine.",
    "Merci à tous, bonne journée.",
];
const EN: [&str; 8] = [
    "Hello everyone, let's start with the next release.",
    "We compared both options yesterday. We decided to keep Whisper.",
    "The fifteen thousand euro budget is approved for the first quarter.",
    "Alice must tell the first users on Friday.",
    "Marc will prepare the demo for Monday.",
    "We still don't know who will handle support during the holidays.",
    "I suggest we talk about it again next week.",
    "Thanks everyone, have a good day.",
];

/// Mots courants propres à une langue : assez pour distinguer français et anglais.
fn looks_english(text: &str) -> bool {
    let count = |words: &[&str]| {
        text.to_lowercase()
            .split(|c: char| !c.is_alphabetic())
            .filter(|w| words.contains(w))
            .count()
    };
    count(&["the", "is", "to", "for", "and", "was", "will", "of", "who"])
        > count(&[
            "le", "la", "les", "des", "est", "pour", "et", "une", "du", "qui",
        ])
}

fn request(lines: &[&str]) -> SynthesisRequest {
    let source = |(i, text): (usize, &&str)| Source {
        label: format!("P{i}"),
        reference: SourceRef::Segment {
            segment: SegmentId::new(format!("s{i}")).unwrap(),
            revision: RevisionNumber::FIRST,
        },
        text: text.to_string(),
    };
    SynthesisRequest {
        destination: LOCAL_DESTINATION.into(),
        model: "local".into(),
        body: String::new(),
        reserve_micro_euros: 0,
        sources: lines.iter().enumerate().map(source).collect(),
        progress: Default::default(),
    }
}

/// `ZVENO_LLAMA=… ZVENO_LLAMA_MODELE=… cargo test --release --test anglais -- --ignored
/// --nocapture`. Réunion dans une langue, réponses dans l'autre : le cas le plus fragile.
#[test]
#[ignore = "moteur et modèle locaux nécessaires"]
fn reponses_du_modele_dans_la_langue_de_l_application() {
    let engine = LocalTransport::new(LocalConfig::from_env().unwrap());
    for (lines, lang) in [(FR, Lang::En), (EN, Lang::Fr)] {
        let text = with(lang, || {
            let found = parse_response(&engine.send(&request(&lines[1..6])).unwrap()).unwrap();
            assert!(found.len() >= 3, "{found:?}");
            let mut texts: Vec<_> = found.into_iter().map(|i| i.text).collect();
            let passages: Vec<String> = lines[1..6].iter().map(|l| l.to_string()).collect();
            texts.push(engine.ask("Budget ?", &passages).unwrap().text);
            texts.join("\n")
        });
        println!("--- application {}\n{text}", lang.key());
        assert_eq!(looks_english(&text), lang == Lang::En, "{text}");
    }
}

#[allow(dead_code)]
#[path = "../examples/demo.rs"]
mod demo;

const NOW: i64 = 1_797_938_400_000;

struct Window {
    ctx: egui::Context,
    zveno: Zveno,
    seen: BTreeSet<String>,
}

impl Window {
    /// Dessine sans écran jusqu'à ce qu'un texte attendu soit visible, en gardant tout le reste.
    fn until(&mut self, expected: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let input = common::window::screen(1400.0, 2400.0, vec![]);
            let mut output = self.ctx.run_ui(input, |ui| self.zveno.frame(ui));
            let mut found = false;
            for shape in std::mem::take(&mut output.shapes) {
                if let egui::Shape::Text(text) = shape.shape {
                    let text = text.galley.text().to_owned();
                    found |= text.contains(expected);
                    self.seen.insert(text);
                }
            }
            output.drop_without_applying_deltas();
            if found {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "« {expected} » absent de {:#?}",
                self.seen
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

/// Un accent ou un mot courant français. Les noms des langues restent dans leur langue.
fn french(text: &str) -> bool {
    text != "Français"
        && (text.contains(|c: char| "éèêàçùôîœÉÀ«".contains(c))
            || text
                .to_lowercase()
                .split(|c: char| !c.is_alphabetic())
                .any(|w| {
                    [
                        "le",
                        "la",
                        "les",
                        "des",
                        "une",
                        "du",
                        "pour",
                        "dans",
                        "est",
                        "sur",
                        "vous",
                        "aucun",
                        "aucune",
                        "réunion",
                        "choisir",
                        "enregistrer",
                        "fermer",
                    ]
                    .contains(&w)
                }))
}

#[test]
fn ecrans_en_anglais_et_changement_immediat() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("anglais");
    let _ = std::fs::remove_dir_all(&dir);
    let note = demo::populate(&dir, NOW);
    let (mut store, book) = Store::open(&dir).unwrap();
    assert_eq!(settings::initial_language(&mut store, true), Lang::En);
    lang::set(Lang::En);
    let ctx = egui::Context::default();
    let wake = ctx.clone();
    let mut w = Window {
        zveno: Zveno::new(store, book, move || wake.request_repaint()),
        ctx,
        seen: BTreeSet::new(),
    };
    w.until("Recent notes");
    w.zveno.show_calendar();
    w.until("No calendar connected");
    w.zveno.open(&note);
    w.until("Zveno release plan");
    w.zveno.show_transcript(None);
    w.until("We decided to keep Whisper.");
    w.zveno.show_review();
    w.until("Keep Whisper for transcription.");
    w.zveno.open(&note);
    let suggested = zveno_core::actions::suggested(None, Some(20_805));
    let text = format!(
        "{}\n\n- [ ] Call Marc{suggested}\n",
        w.zveno.text().unwrap()
    );
    w.zveno.edit(text, std::time::Instant::now());
    w.zveno.show_preview = true;
    w.until("Who?");
    w.zveno.check_actions();
    w.until("Not an action");
    w.zveno
        .answer_action(zveno::ui::actions::Answer::NotAnAction);
    w.until("Action removed");
    w.zveno.undo_removal();
    w.zveno.start_export();
    w.until("Export as Markdown");
    w.zveno.export = None;
    w.zveno.capture_prompt = true;
    w.until("New recording");
    w.zveno.capture_prompt = false;
    w.zveno.settings();
    for (tab, expected) in [
        (SettingsTab::General, "Application language"),
        (SettingsTab::Assistant, "External provider"),
        (SettingsTab::Agenda, "Or import an export"),
        (SettingsTab::Privacy, "Tell the participants"),
        (SettingsTab::Audio, "Local transcription"),
    ] {
        w.zveno.set_settings_tab(tab);
        w.until(expected);
    }
    w.zveno.set_settings_tab(SettingsTab::Assistant);
    w.zveno.set_mcp(true);
    w.until("Set up in an agent…");
    for (agent, expected) in [
        (Agent::ClaudeCode, "Open Claude Code."),
        (Agent::ClaudeDesktop, "keep the rest"),
        (Agent::Codex, "new Codex session"),
        (Agent::Hermes, "four tools"),
    ] {
        w.zveno.open_mcp_guide(agent);
        w.until(expected);
    }
    // Mise à jour : bandeau et réglage.
    w.zveno.attach_updates(
        || {
            Ok(vec![zveno::updates::Release {
                version: zveno::updates::Version::parse("999.0.1").unwrap(),
                notes: "### New\n\n- **Faster** summaries.".into(),
            }])
        },
        true,
    );
    w.zveno.set_settings_tab(SettingsTab::General);
    w.until("Zveno 999.0.1 is available");
    w.until("Tell me when a new version is available");
    assert!(
        !w.seen.contains("Later"),
        "bandeau en double dans les Réglages"
    );
    w.zveno.settings();
    w.until("Later");
    w.zveno.settings();
    let left: Vec<_> = w.seen.iter().filter(|t| french(t)).collect();
    assert!(left.is_empty(), "restés en français : {left:#?}");

    // Le choix s'applique tout de suite et reste retenu.
    w.zveno.set_settings_tab(SettingsTab::General);
    w.zveno.set_language(Some(Lang::Fr));
    w.until("Langue de l’application");
    let (mut store, _) = w.zveno.shutdown().unwrap();
    assert_eq!(settings::initial_language(&mut store, true), Lang::Fr);
}

#[test]
fn premier_lancement_suit_le_systeme_un_ancien_carnet_reste_en_francais() {
    let open = |name: &str| {
        let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        let _ = std::fs::remove_dir_all(&dir);
        Store::open(&dir).unwrap().0
    };
    let mut old = open("langue-ancien");
    assert_eq!(settings::initial_language(&mut old, true), Lang::Fr);
    let mut new = open("langue-nouveau");
    assert_eq!(settings::initial_language(&mut new, false), Lang::system());
    // Des notes écrites ensuite ne changent pas la langue.
    assert_eq!(settings::initial_language(&mut new, true), Lang::system());
}
