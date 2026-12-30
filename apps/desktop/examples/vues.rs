//! E01 · Captures des vues du carnet pour la revue d'interface, sur une base fictive.
//!
//! `cargo run --release --example vues -- DOSSIER_BASE DOSSIER_SORTIE`, sous un affichage
//! (Xvfb pour les essais). Ouvre tour à tour l'accueil, une note, le verbatim, la relecture,
//! l'export et les réglages, et écrit une image PPM par vue. Ne touche à aucun périphérique.
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use zveno::{
    storage::Store,
    ui::{Zveno, settings::SettingsTab},
};

const VIEWS: [&str; 11] = [
    "accueil",
    "note",
    "apercu",
    "verbatim",
    "relecture",
    "export",
    "reglages",
    "assistant",
    "audio",
    "question",
    "barre",
];

struct App {
    zveno: Zveno,
    out: PathBuf,
    step: usize,
    since: Instant,
    shot: bool,
}

fn save(path: PathBuf, image: Arc<egui::ColorImage>) {
    let [w, h] = image.resolution();
    let mut data = format!("P6\n{w} {h}\n255\n").into_bytes();
    for p in image.pixels() {
        data.extend_from_slice(&[p.r(), p.g(), p.b()]);
    }
    std::fs::write(path, data).expect("image écrite");
}

impl App {
    fn show(&mut self, view: &str) {
        match view {
            "note" => {
                let id = self.zveno.entries().first().map(|e| e.id.clone());
                if let Some(id) = id {
                    self.zveno.open(&id);
                }
            }
            "apercu" => {
                // Compte rendu fictif, lu en mode aperçu à la place de l'éditeur.
                let mut text = self.zveno.text().unwrap_or_default().to_owned();
                text.push_str(sample("\n\n## Compte rendu\n\nLe **sondage** part dès lundi.\n\n\
                     ### Décisions\n\n- Sondage retenu pour choisir la date.\n\n\
                     ### Actions\n\n- **Alex** prévient les bénévoles.\n\
                     - Relire l'affiche avant jeudi.\n\n\
                     _Rédigé sur cet ordinateur à partir du verbatim. À relire._\n", "\n\n## Meeting summary\n\nThe first release keeps **Whisper** for transcription. The Debian \
                     package is ready.\n\n\
                     ### Decisions\n\n- Keep Whisper for transcription.\n\n\
                     ### Actions\n\n- **Alice** writes the install guide by Friday.\n\
                     - **Marc** records the demo video on Monday.\n\n\
                     _Written on this computer from the transcript. Please review._\n"));
                self.zveno.edit(text, Instant::now());
                self.zveno.show_preview = true;
            }
            "verbatim" => self.zveno.show_transcript(None),
            "relecture" => self.zveno.show_review(),
            "export" => self.zveno.start_export(),
            "reglages" => self.zveno.settings(),
            "assistant" => self.zveno.set_settings_tab(SettingsTab::Assistant),
            "audio" => self.zveno.set_settings_tab(SettingsTab::Audio),
            "barre" => {
                self.zveno.open_command_bar();
                self.zveno.probe_type_in_command_bar("sondage");
            }
            "question" => {
                // Retour à la note, verbatim ouvert, puis une question fictive.
                self.zveno.settings();
                self.zveno.show_transcript(None);
                self.zveno
                    .probe_ask_meeting("Qu'a-t-on décidé pour le sondage ?");
            }
            _ => {}
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.zveno.frame(ui);
        let ctx = ui.ctx().clone();
        if self.step >= VIEWS.len() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(50));
        // Laisser chaque vue se charger (lectures de la base) avant la capture.
        if self.since.elapsed() < Duration::from_millis(1500) || self.zveno.probe_assistant_busy() {
            return;
        }
        if !self.shot {
            let path = self
                .out
                .join(format!("{}-{}.ppm", self.step, VIEWS[self.step]));
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                egui::ScreenshotCallback::new(move |image| save(path, image)),
            ));
            self.shot = true;
            return;
        }
        if self.since.elapsed() < Duration::from_millis(2000) {
            return;
        }
        self.step += 1;
        if self.step == VIEWS.len() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let view = VIEWS[self.step];
        self.show(view);
        self.since = Instant::now();
        self.shot = false;
    }
}

/// Contenu fictif d'une note, dans la langue des vues.
fn sample(fr: &'static str, en: &'static str) -> &'static str {
    match zveno_i18n::lang::lang() {
        zveno_i18n::lang::Lang::Fr => fr,
        zveno_i18n::lang::Lang::En => en,
    }
}

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1).map(PathBuf::from);
    let (Some(base), Some(out)) = (args.next(), args.next()) else {
        eprintln!("Usage : vues DOSSIER_BASE DOSSIER_SORTIE");
        std::process::exit(2);
    };
    std::fs::create_dir_all(&out).expect("dossier de sortie");
    let (store, book) = Store::open(&base).expect("base fictive");
    let width: f32 = std::env::var("VUES_LARGEUR")
        .ok()
        .and_then(|w| w.parse().ok())
        .unwrap_or(1200.0);
    // Les vues de référence sont en français ; VUES_LANGUE=en montre l'autre version.
    if std::env::var("VUES_LANGUE").as_deref() == Ok("en") {
        zveno_i18n::lang::set(zveno_i18n::lang::Lang::En);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Zveno")
            .with_inner_size([width, 780.0])
            .with_decorations(false),
        ..Default::default()
    };
    let theme = match std::env::var("ZVENO_THEME").as_deref() {
        Ok("sombre") => Some(egui::Theme::Dark),
        _ => Some(egui::Theme::Light),
    };
    eframe::run_native(
        "Zveno",
        options,
        Box::new(move |cc| {
            zveno::ui::theme::install(&cc.egui_ctx, theme);
            let ctx = cc.egui_ctx.clone();
            let mut zveno = Zveno::new(store, book, move || ctx.request_repaint());
            zveno.custom_window = true;
            Ok(Box::new(App {
                zveno,
                out,
                step: 0,
                since: Instant::now(),
                shot: false,
            }))
        }),
    )
}
