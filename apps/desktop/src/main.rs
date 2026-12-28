//! Carnet Linux. Options :
//! - `--dossier CHEMIN` : base dans ce dossier privé au lieu du dossier de données habituel ;
//! - `--nouvelle` : ouvre directement une nouvelle note (commande locale, F01) ;
//! - `--agenda` : ouvre directement la vue calendrier de l'agenda (B06) ;
//! - `--f01` : mesure automatique du premier caractère à froid puis à chaud, puis fermeture.
//!   À n'utiliser qu'avec `--dossier` sur un dossier jetable.
//!
//! L'icône de la barre du haut (B01) démarre si le bureau l'accepte. `CARNET_ICONE=0` la coupe.

use carnet_core::lang::{self, Lang};
use carnet_core::{t, tf};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui;
use zveno::storage::Store;
use zveno::tray::Tray;
use zveno::ui::Carnet;

#[derive(Default)]
struct F01 {
    step: u8,
    since: Option<Instant>,
    cold: Option<Duration>,
    warm: Option<Duration>,
}

struct App {
    carnet: Carnet,
    /// B01 · Icône de la barre du haut, absente si le bureau ne l'accepte pas.
    tray: Option<Tray>,
    /// A05 · Essai automatisé (`--essai-a05`).
    trial: Option<zveno::ui::trial::Trial>,
    /// B01 · Garde d'instance unique ; reçoit les demandes d'affichage d'une relance.
    instance: Option<zveno::instance::Instance>,
    launch: Instant,
    f01: Option<F01>,
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _: &egui::Context, raw: &mut egui::RawInput) {
        let Some(f01) = &mut self.f01 else { return };
        let ctrl_n = egui::Event::Key {
            key: egui::Key::N,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        match f01.step {
            // 0 : première image ; 1 : nouvelle note ouverte, premier caractère.
            // Collage avec image et lien distants, aperçu ouvert : rien ne doit être chargé.
            1 => raw.events.push(egui::Event::Paste(
                "X ![plan](https://exemple.invalid/p.png) [lien](https://exemple.invalid)".into(),
            )),
            // 3 : à chaud, Ctrl+N ; 4 : premier caractère.
            3 => {
                f01.since = Some(Instant::now());
                raw.events.push(ctrl_n);
            }
            4 => raw.events.push(egui::Event::Text("Y".into())),
            _ => {}
        }
    }

    /// Appelée à chaque passe, et seule quand la fenêtre est masquée (B01).
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if let Some(instance) = &self.instance {
            for wake in instance.shown.try_iter().collect::<Vec<_>>() {
                self.carnet
                    .tray_command(zveno::tray::TrayCommand::Open, ctx);
                if wake == zveno::instance::Wake::Palette {
                    self.carnet.open_command_bar();
                }
            }
        }
        if let Some(tray) = &self.tray {
            while let Ok(command) = tray.commands.try_recv() {
                self.carnet.tray_command(command, ctx);
            }
            tray.publish(self.carnet.tray_state());
        }
        // T05 · Sous Wayland, une fenêtre recouverte ne se dit pas invisible (`visible()` vaut
        // `None`) et `ui` n'est plus appelée : fin de réunion, alertes et rappels passent ici.
        if ctx.input(|i| i.viewport().visible()) != Some(true) {
            self.carnet.background(ctx);
        }
        if let Some(trial) = &mut self.trial
            && !trial.done()
            && self.carnet.drive_trial(trial, ctx)
        {
            self.carnet.quit();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.carnet.frame(ui);
        let Some(f01) = &mut self.f01 else { return };
        let text = self.carnet.text().unwrap_or_default().to_owned();
        match f01.step {
            0 => {
                self.carnet.show_preview = true;
                self.carnet.new_note();
                f01.step = 1;
            }
            1 | 4 if text.is_empty() => {}
            1 => {
                f01.cold = Some(self.launch.elapsed());
                f01.step = 2;
            }
            2 if self.carnet.first_save.is_some() => f01.step = 3,
            3 => f01.step = 4,
            4 => {
                f01.warm = f01.since.map(|t| t.elapsed());
                f01.step = 5;
            }
            5 => {
                let ms = |d: Option<Duration>| d.map_or(f64::NAN, |d| d.as_secs_f64() * 1000.0);
                println!(
                    "F01 · froid {:.0} ms (lancement → premier caractère affiché) · chaud {:.1} ms (Ctrl+N → premier caractère) · {} notes",
                    ms(f01.cold),
                    ms(f01.warm),
                    self.carnet.entries().len()
                );
                f01.step = 6;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
        if f01.step < 6 {
            ui.ctx().request_repaint();
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.carnet.shutdown();
        zveno::log::stopped();
    }
}

fn main() -> eframe::Result {
    let launch = Instant::now();
    lang::set(Lang::system());
    // L10 · Avant la fenêtre, le verrou et l'instance unique : l'agent lit pendant que le carnet
    // est ouvert. La sortie standard ne porte alors que le protocole.
    if std::env::args().nth(1).as_deref() == Some(zveno::mcp::COMMAND) {
        std::process::exit(zveno::mcp::run(std::env::args().skip(2)));
    }
    let mut args = std::env::args().skip(1);
    let (mut dir, mut new_note, mut f01, mut trial) = (None, false, false, false);
    let (mut hidden, mut palette, mut calendar) = (false, false, false);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dossier" => dir = args.next().map(PathBuf::from),
            "--nouvelle" => new_note = true,
            "--f01" => f01 = true,
            "--essai-a05" => trial = true,
            "--palette" => palette = true,
            "--agenda" => calendar = true,
            zveno::autostart::BACKGROUND_FLAG => hidden = true,
            other => {
                eprintln!(
                    "{}",
                    tf!("Option inconnue : {other}", "Unknown option: {other}")
                );
                std::process::exit(2);
            }
        }
    }
    if trial && dir.is_none() {
        eprintln!(
            "{}",
            t!(
                "--essai-a05 exige --dossier sur un dossier jetable",
                "--essai-a05 requires --dossier with a disposable folder"
            )
        );
        std::process::exit(2);
    }
    let trial_dir = trial.then(|| dir.clone()).flatten();
    if f01 && dir.is_none() {
        eprintln!(
            "{}",
            t!(
                "--f01 exige --dossier sur un dossier jetable",
                "--f01 requires --dossier with a disposable folder"
            )
        );
        std::process::exit(2);
    }
    let default_dir = dir.is_none();
    let Some(dir) = dir.or_else(Store::default_dir) else {
        eprintln!(
            "{}",
            t!(
                "Dossier de données introuvable : définir XDG_DATA_HOME ou HOME",
                "Data folder not found: set XDG_DATA_HOME or HOME"
            )
        );
        std::process::exit(1);
    };
    // Notes créées sous l'ancien nom, seulement dans l'emplacement habituel.
    if default_dir {
        match zveno::former_name::adopt_data(&dir) {
            Ok(true) => eprintln!(
                "{}",
                tf!("Notes reprises dans {}", "Notes moved to {}", dir.display())
            ),
            Ok(false) => {}
            Err(err) => {
                eprintln!(
                    "{}",
                    tf!(
                        "Reprise des notes d'edwin-granola impossible : {err}. Quittez l'ancienne application, puis relancez Zveno.",
                        "Could not take over the edwin-granola notes: {err}. Quit the old application, then start Zveno again."
                    )
                );
                std::process::exit(1);
            }
        }
    }
    // D-Bus permet de réafficher le carnet. Store::open garantit l'exclusivité même sans bus.
    let repaint: std::sync::Arc<std::sync::OnceLock<egui::Context>> = Default::default();
    let instance = if f01 {
        None
    } else {
        let key = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        let repaint = repaint.clone();
        let wake = if palette {
            zveno::instance::Wake::Palette
        } else {
            zveno::instance::Wake::Show
        };
        match zveno::instance::start(&key, wake, move || {
            if let Some(ctx) = repaint.get() {
                ctx.request_repaint();
            }
        }) {
            zveno::instance::Start::First(instance) => Some(instance),
            zveno::instance::Start::Shown => {
                eprintln!(
                    "{}",
                    t!(
                        "Zveno est déjà ouvert sur ce dossier : fenêtre réaffichée.",
                        "Zveno is already open on this folder: showing its window."
                    )
                );
                std::process::exit(0);
            }
            zveno::instance::Start::Unavailable => None,
        }
    };
    let data_dir = dir.clone();
    // C22 · Un dossier choisi (démo, essai) garde son journal avec lui.
    let logs = if default_dir {
        zveno::log::default_dir()
    } else {
        Some(dir.join("journal"))
    };
    if let Some(logs) = logs.filter(|_| !f01) {
        // Le dossier de données est créé, privé, par la base : le faire d'abord ici aussi.
        let opened = Store::prepare_dir(&dir)
            .map_err(|_| ())
            .and_then(|()| zveno::log::start(&logs).map_err(|_| ()));
        if opened.is_err() {
            eprintln!(
                "{}",
                t!(
                    "Journal technique indisponible.",
                    "Technical log unavailable."
                )
            );
        }
    }
    zveno::log::info("application.demarrage", &zveno::log::machine());
    let opening = Instant::now();
    let (mut store, book) = match Store::open(&dir) {
        Ok(opened) => opened,
        Err(err) => {
            // Un second lancement n'est pas une fin anormale du premier.
            zveno::log::error("base.ouverture_refusee", &[("cause", err.code().into())]);
            zveno::log::flush();
            eprintln!(
                "{}",
                tf!(
                    "Ouverture de Zveno impossible : {err}",
                    "Zveno could not start: {err}"
                )
            );
            std::process::exit(1);
        }
    };
    lang::set(zveno::ui::settings::initial_language(
        &mut store,
        book.notes().next().is_some(),
    ));
    zveno::log::running();
    zveno::log::info(
        "base.ouverte",
        &[
            ("duree", opening.elapsed().into()),
            ("notes", book.notes().count().into()),
        ],
    );
    if default_dir
        && let Some(autostart) = zveno::autostart::dir()
        && let Err(err) =
            zveno::former_name::adopt_autostart(&autostart, &zveno::autostart::program())
    {
        eprintln!(
            "{}",
            tf!(
                "Lancement à l'ouverture de session non repris : {err}",
                "Start at login could not be carried over: {err}"
            )
        );
    }
    // E01 · thème du système, ou imposé par CARNET_THEME=clair|sombre (captures, essais).
    let forced = match std::env::var("CARNET_THEME").as_deref() {
        Ok("clair") => Some(egui::Theme::Light),
        Ok("sombre") => Some(egui::Theme::Dark),
        _ => None,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Zveno")
            .with_app_id("zveno")
            .with_inner_size([1200.0, 780.0])
            .with_min_inner_size([560.0, 420.0])
            .with_decorations(!zveno::ui::window::custom() || f01),
        ..Default::default()
    };
    eframe::run_native(
        "Zveno",
        options,
        Box::new(move |cc| {
            zveno::ui::theme::install(&cc.egui_ctx, forced);
            let _ = repaint.set(cc.egui_ctx.clone());
            let ctx = cc.egui_ctx.clone();
            let mut carnet = Carnet::new(store, book, move || ctx.request_repaint());
            // CARNET_ICONE=0 désactive l'icône (captures d'écran, essais).
            let tray = (std::env::var("CARNET_ICONE").as_deref() != Ok("0") && !f01)
                .then(|| {
                    let ctx = cc.egui_ctx.clone();
                    Tray::start(move || ctx.request_repaint())
                })
                .flatten();
            // S05 · moteur et modèle de synthèse trouvés sans variable d'environnement.
            carnet.attach_data_dir(data_dir.clone());
            // B02 · agenda lu par le lien iCal secret rangé au trousseau, sinon par la copie
            // d'un export importé (adresse secrète désactivée par l'organisation).
            if !f01 {
                let ctx = cc.egui_ctx.clone();
                let file = zveno::agenda_file::path(&data_dir);
                carnet.attach_agenda(zveno::agenda::Watcher::start(
                    move || {
                        use zveno::agenda::Source;
                        use zveno::inference::{KeyringSecrets, SecretStore};
                        let link = KeyringSecrets::app(zveno::agenda::LINK_ACCOUNT)
                            .ok()
                            .and_then(|entry| entry.read().ok())
                            .and_then(|secret| String::from_utf8(secret.expose().to_vec()).ok());
                        // Le lien d'abord ; s'il échoue, l'export importé prend le relais.
                        link.map(Source::Link)
                            .into_iter()
                            .chain(file.exists().then(|| Source::File(file.clone())))
                            .collect()
                    },
                    move || ctx.request_repaint(),
                ));
                // B05 · proposer une note quand une autre application ouvre le micro.
                let ctx = cc.egui_ctx.clone();
                carnet.attach_visio(zveno::capture::meeting_apps::Watcher::start(move || {
                    ctx.request_repaint()
                }));
            }
            if tray.is_none() && !f01 {
                eprintln!(
                    "{}",
                    t!(
                        "Icône de la barre du haut indisponible. Sous Ubuntu, activer l'extension « Ubuntu AppIndicators ».",
                        "Top bar icon unavailable. On Ubuntu, enable the “Ubuntu AppIndicators” extension."
                    )
                );
            }
            if new_note && !f01 {
                carnet.new_note();
            }
            if palette && !f01 {
                carnet.open_command_bar();
            }
            if calendar && !f01 {
                carnet.show_calendar();
            }
            carnet.keep_in_background = tray.is_some() && zveno::tray::can_hide_window();
            // B01 · Lancé à l'ouverture de session : fenêtre masquée, seulement si l'icône
            // existe pour la rouvrir.
            if hidden && carnet.keep_in_background && !f01 {
                cc.egui_ctx
                    .send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
            zveno::log::info(
                "application.prete",
                &[
                    ("duree", launch.elapsed().into()),
                    ("icone", tray.is_some().into()),
                ],
            );
            carnet.custom_window = zveno::ui::window::custom() && !f01;
            Ok(Box::new(App {
                carnet,
                tray,
                trial: trial_dir.map(zveno::ui::trial::Trial::new),
                instance,
                launch,
                f01: f01.then(F01::default),
            }))
        }),
    )
}
