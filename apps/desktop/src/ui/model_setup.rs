//! Mise en place des modèles locaux depuis les réglages : moteur trouvé tout seul, modèle
//! trouvé, choisi ou téléchargé sur un clic (progression, pause, reprise). S05 pour la
//! synthèse, T02 pour la transcription.
use carnet_core::{t, tf};
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use super::{Carnet, theme};
use crate::inference::model::{self, Download, ModelSpec, Phase, SYNTHESIS, TRANSCRIPTION};
use crate::inference::{LocalConfig, LocalTransport};
use eframe::egui::{self, RichText};

#[derive(Default)]
pub(super) struct State {
    download: Option<Download>,
    pick: Option<Receiver<Result<Option<PathBuf>, String>>>,
    status: Option<String>,
    /// Débit : (instant, octets) au début de la mesure.
    since: Option<(std::time::Instant, u64)>,
}

/// Les notes, l'agenda et une IA en ligne restent utilisables.
fn too_old() -> &'static str {
    t!(
        "Le processeur de cet ordinateur est trop ancien pour les moteurs locaux (AVX2 requis).",
        "This computer's processor is too old for the local engines (AVX2 required)."
    )
}

impl State {
    fn busy(&self) -> bool {
        self.download.is_some() || self.pick.is_some()
    }
}

/// Choix fait dans la carte d'installation.
#[derive(PartialEq)]
enum Action {
    None,
    Download,
    Choose,
}

fn pick(
    ctx: &egui::Context,
    title: &'static str,
    filter: &'static str,
    globs: &'static [&'static str],
) -> Option<Receiver<Result<Option<PathBuf>, String>>> {
    let (send, receive) = std::sync::mpsc::channel();
    let ctx = ctx.clone();
    std::thread::Builder::new()
        .name("choix-modele".into())
        .spawn(move || {
            let _ = send.send(crate::portal::pick_file(title, filter, globs, &[]));
            ctx.request_repaint();
        })
        .ok()
        .map(|_| receive)
}

/// Carte « Installer le modèle » : téléchargement avec progression, ou choix d'un fichier.
fn install_card(
    ui: &mut egui::Ui,
    state: &mut State,
    data_dir: Option<&std::path::Path>,
    spec: &ModelSpec,
    purpose: &str,
    choose: &str,
) -> Action {
    let p = theme::palette(ui.ctx());
    let busy = state.busy();
    if busy {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(250));
    }
    let mut action = Action::None;
    egui::Frame::new()
        .fill(p.surface)
        .stroke(egui::Stroke::new(1., p.rule))
        .corner_radius(14.)
        .inner_margin(16.)
        .show(ui, |ui| {
            ui.set_width(ui.available_width().min(560.));
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(tf!(
                        "Installer le modèle {}",
                        "Install the {} model",
                        spec.name
                    ))
                    .font(theme::title(ui, 19.)),
                );
                theme::help(ui, purpose);
            });
            ui.label(
                RichText::new(tf!(
                    "{} à télécharger une fois depuis Hugging Face (licence {}).",
                    "{} to download once from Hugging Face ({} license).",
                    model::human(spec.size),
                    spec.license
                ))
                .size(theme::SECONDARY)
                .color(p.muted),
            );
            ui.add_space(10.);
            if let Some(download) = &state.download {
                let (done, total) = download.progress();
                let fraction = done as f32 / total.max(1) as f32;
                let since = *state.since.get_or_insert((std::time::Instant::now(), done));
                let elapsed = since.0.elapsed().as_secs_f64();
                let rate = (done.saturating_sub(since.1)) as f64 / elapsed.max(0.001);
                let text = match download.phase() {
                    Phase::Verifying => {
                        t!("Vérification de l’empreinte…", "Verifying the checksum…").to_owned()
                    }
                    Phase::Downloading if elapsed > 2. && rate > 0. => {
                        let left = (total - done) as f64 / rate;
                        tf!(
                            "{} sur {} · environ {} min restantes",
                            "{} of {} · about {} min left",
                            model::human(done),
                            model::human(total),
                            (left / 60.).ceil() as u64
                        )
                    }
                    Phase::Downloading => {
                        tf!(
                            "{} sur {}",
                            "{} of {}",
                            model::human(done),
                            model::human(total)
                        )
                    }
                };
                ui.add(egui::ProgressBar::new(fraction).text(text));
                ui.add_space(6.);
                if download.phase() == Phase::Downloading
                    && ui.button(t!("Mettre en pause", "Pause")).clicked()
                {
                    download.cancel();
                }
            } else {
                let resume = data_dir.is_some_and(|d| {
                    model::models_dir(d)
                        .join(format!(".{}.part", spec.file))
                        .is_file()
                });
                ui.horizontal_wrapped(|ui| {
                    let label = if resume {
                        t!("Reprendre le téléchargement", "Resume download")
                    } else {
                        t!("Télécharger le modèle", "Download model")
                    };
                    if ui.add_enabled(!busy, theme::primary(ui, label)).clicked() {
                        action = Action::Download;
                    }
                    if ui
                        .add_enabled(!busy, theme::secondary(ui, choose))
                        .clicked()
                    {
                        action = Action::Choose;
                    }
                });
            }
            status(ui, state);
        });
    action
}

fn status(ui: &mut egui::Ui, state: &State) {
    if let Some(status) = &state.status {
        ui.add_space(4.);
        ui.label(RichText::new(status).size(theme::SECONDARY));
    }
}

/// Fin de téléchargement, ou fichier choisi dans le sélecteur.
enum Event {
    Downloaded(Result<PathBuf, String>),
    Picked(Result<Option<PathBuf>, String>),
}

fn poll(state: &mut State) -> Vec<Event> {
    let mut out = Vec::new();
    if let Some(result) = state.download.as_ref().and_then(Download::poll) {
        state.download = None;
        state.since = None;
        out.push(Event::Downloaded(result));
    }
    if let Some(chosen) = state.pick.as_ref().and_then(|rx| rx.try_recv().ok()) {
        state.pick = None;
        out.push(Event::Picked(chosen));
    }
    out
}

/// Choix d'accélération enregistré : il l'emporte sur `CARNET_VULKAN`.
pub(super) fn with_acceleration(mut config: LocalConfig, pref: Option<&str>) -> LocalConfig {
    match pref {
        Some("gpu") => config.gpu = config.gpu_program.is_some() || config.gpu,
        Some("cpu") => config.gpu = false,
        _ => {}
    }
    config
}

impl Carnet {
    /// Dossier de données connu : cherche le moteur et le modèle de synthèse locale.
    pub fn attach_data_dir(&mut self, dir: PathBuf) {
        self.data_dir = Some(dir);
        self.refresh_local();
        self.refresh_speech();
    }

    /// Relit moteur et modèle de transcription, avec le choix d'accélération enregistré.
    pub(super) fn refresh_speech(&mut self) {
        let config = crate::speech::Config::discover(
            self.data_dir.as_deref(),
            self.speech_choice.as_deref(),
        );
        if config.as_ref().map(|c| &c.model) == self.transcription.model() {
            return;
        }
        self.transcription = super::recording::Transcription::new(
            config,
            self.speech_gpu_pref.as_deref(),
            self.speech_lang_pref.as_deref(),
        );
    }

    /// Relit moteur et modèle. Ne relance pas le moteur si rien n'a changé.
    fn refresh_local(&mut self) {
        let Some(dir) = &self.data_dir else { return };
        let Some((config, origin)) = LocalConfig::discover(dir, self.local_choice.as_deref())
        else {
            self.local_origin = None;
            return;
        };
        let config = with_acceleration(config, self.acceleration_pref.as_deref());
        if self.local.as_ref().map(|l| l.config()) != Some(&config) {
            self.local = Some(std::sync::Arc::new(LocalTransport::new(config)));
        }
        self.local_origin = Some(origin);
    }

    /// Événements du téléchargement et du sélecteur.
    fn model_events(&mut self) {
        for event in poll(&mut self.model_setup) {
            match event {
                Event::Downloaded(Ok(_)) => {
                    // Le modèle téléchargé passe devant un fichier choisi auparavant.
                    self.local_choice = None;
                    self.save_preference(model::CHOSEN_KEY, "");
                    self.refresh_local();
                    self.model_setup.status = Some(
                        t!(
                            "Modèle installé : la synthèse locale est prête.",
                            "Model installed: local summaries are ready."
                        )
                        .into(),
                    );
                }
                Event::Downloaded(Err(e)) | Event::Picked(Err(e)) => {
                    self.model_setup.status = Some(e)
                }
                Event::Picked(Ok(None)) => {}
                Event::Picked(Ok(Some(path))) if model::is_gguf(&path) => {
                    self.save_preference(model::CHOSEN_KEY, &path.to_string_lossy());
                    self.local_choice = Some(path);
                    self.refresh_local();
                    self.model_setup.status = None;
                }
                Event::Picked(Ok(Some(_))) => {
                    self.model_setup.status = Some(
                        t!(
                            "Ce fichier n’est pas un modèle GGUF.",
                            "This file is not a GGUF model."
                        )
                        .into(),
                    );
                }
            }
        }
    }

    fn pick_model(&mut self, ctx: &egui::Context) {
        self.model_setup.pick = pick(
            ctx,
            t!("Choisir un modèle de synthèse", "Choose a summary model"),
            t!("Modèle GGUF (.gguf)", "GGUF model (.gguf)"),
            &["*.gguf"],
        );
    }

    /// Événements du modèle de transcription.
    fn speech_events(&mut self) {
        for event in poll(&mut self.speech_setup) {
            match event {
                Event::Downloaded(Ok(_)) => {
                    self.speech_choice = None;
                    self.save_preference(model::SPEECH_CHOSEN_KEY, "");
                    self.refresh_speech();
                    self.speech_setup.status = Some(
                        t!("Modèle installé : la transcription est prête pour la prochaine capture.", "Model installed: transcription is ready for the next recording.")
                            .into(),
                    );
                }
                Event::Downloaded(Err(e)) | Event::Picked(Err(e)) => {
                    self.speech_setup.status = Some(e)
                }
                Event::Picked(Ok(None)) => {}
                Event::Picked(Ok(Some(path))) if model::is_ggml(&path) => {
                    self.save_preference(model::SPEECH_CHOSEN_KEY, &path.to_string_lossy());
                    self.speech_choice = Some(path);
                    self.refresh_speech();
                    self.speech_setup.status = None;
                }
                Event::Picked(Ok(Some(_))) => {
                    self.speech_setup.status = Some(
                        t!(
                            "Ce fichier n’est pas un modèle Whisper (ggml).",
                            "This file is not a Whisper model (ggml)."
                        )
                        .into(),
                    );
                }
            }
        }
    }

    /// Partie « Transcription locale » quand le modèle manque, sinon la ligne du modèle.
    /// Renvoie vrai si la transcription est prête.
    pub(super) fn speech_setup(&mut self, ui: &mut egui::Ui) -> bool {
        self.speech_events();
        let p = theme::palette(ui.ctx());
        if let Some(path) = self.transcription.model() {
            let file = path
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut change = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(tf!("Modèle : {file}", "Model: {file}"))
                        .size(theme::SECONDARY)
                        .color(p.muted),
                );
                change = ui
                    .add_enabled(
                        !self.speech_setup.busy(),
                        egui::Button::new(t!("Changer…", "Change…")).small(),
                    )
                    .clicked();
            });
            if change {
                self.pick_speech(ui.ctx());
            }
            status(ui, &self.speech_setup);
            return true;
        }
        if !crate::process::engines_supported() {
            ui.label(RichText::new(too_old()).size(theme::UI).color(p.muted));
            return false;
        }
        if !crate::speech::program_available() {
            ui.label(
                RichText::new(
                    t!("Moteur de transcription absent de cette installation. Réinstallez Zveno, ou compilez carnet-whisper (README).", "The transcription engine is missing from this installation. Reinstall Zveno, or build carnet-whisper (README)."),
                )
                .size(theme::UI)
                .color(p.muted),
            );
            return false;
        }
        let dir = self.data_dir.clone();
        match install_card(
            ui,
            &mut self.speech_setup,
            dir.as_deref(),
            &TRANSCRIPTION,
            t!(
                "Ensuite, vos réunions sont transcrites sur cet ordinateur : le son ne part nulle part.",
                "Your meetings are then transcribed on this computer: the audio goes nowhere."
            ),
            t!("Choisir un fichier .bin…", "Choose a .bin file…"),
        ) {
            Action::Download => self.start_download(ui.ctx(), true),
            Action::Choose => self.pick_speech(ui.ctx()),
            Action::None => {}
        }
        false
    }

    fn pick_speech(&mut self, ctx: &egui::Context) {
        self.speech_setup.pick = pick(
            ctx,
            t!(
                "Choisir un modèle de transcription",
                "Choose a transcription model"
            ),
            t!("Modèle Whisper (.bin)", "Whisper model (.bin)"),
            &["*.bin"],
        );
    }

    fn start_download(&mut self, ctx: &egui::Context, speech: bool) {
        let Some(dir) = self.data_dir.clone() else {
            return;
        };
        let (state, spec) = if speech {
            (&mut self.speech_setup, TRANSCRIPTION)
        } else {
            (&mut self.model_setup, SYNTHESIS)
        };
        let ctx = ctx.clone();
        state.status = None;
        state.since = None;
        state.download = Some(Download::start(spec, &dir, move || ctx.request_repaint()));
    }

    /// Partie « Synthèse locale » des réglages quand le moteur ou le modèle manque, et
    /// ligne d'état du modèle quand tout est prêt. Renvoie vrai si la synthèse est prête.
    pub(super) fn model_setup(&mut self, ui: &mut egui::Ui) -> bool {
        self.model_events();
        let p = theme::palette(ui.ctx());
        let busy = self.model_setup.busy();
        if let (Some(local), Some(origin)) = (&self.local, &self.local_origin) {
            let file = local
                .config()
                .model
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            let mut change = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(tf!(
                        "Modèle : {file} · {}",
                        "Model: {file} · {}",
                        origin.label()
                    ))
                    .size(theme::SECONDARY)
                    .color(p.muted),
                );
                change = ui
                    .add_enabled(!busy, egui::Button::new(t!("Changer…", "Change…")).small())
                    .clicked();
            });
            if change {
                self.pick_model(ui.ctx());
            }
            self.model_status(ui);
            return true;
        }
        if self.local.is_some() {
            // Moteur imposé par les variables d'environnement.
            return true;
        }
        if !crate::process::engines_supported() {
            ui.label(RichText::new(too_old()).size(theme::UI).color(p.muted));
            return false;
        }
        if model::find_program().is_none() {
            ui.label(
                RichText::new(
                    t!("Moteur de synthèse absent de cette installation. Réinstallez Zveno, ou compilez carnet-llama (README, « Synthèse locale sur le poste »).", "The summary engine is missing from this installation. Reinstall Zveno, or build carnet-llama (README)."),
                )
                .size(theme::UI)
                .color(p.muted),
            );
            return false;
        }
        let dir = self.data_dir.clone();
        match install_card(
            ui,
            &mut self.model_setup,
            dir.as_deref(),
            &SYNTHESIS,
            t!(
                "Ensuite, les synthèses, rattrapages et questions sont calculés sur cet ordinateur : rien ne part ailleurs.",
                "Summaries, catch-ups and questions are then computed on this computer: nothing is sent elsewhere."
            ),
            t!("Choisir un fichier .gguf…", "Choose a .gguf file…"),
        ) {
            Action::Download => self.start_download(ui.ctx(), false),
            Action::Choose => self.pick_model(ui.ctx()),
            Action::None => {}
        }
        false
    }

    fn model_status(&self, ui: &mut egui::Ui) {
        status(ui, &self.model_setup);
    }
}
