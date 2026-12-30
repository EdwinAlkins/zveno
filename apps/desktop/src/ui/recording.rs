//! Préparation sans flux. Seul le bouton de confirmation peut ouvrir les deux lecteurs.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};
use zveno_core::lang::{self, Lang};
use zveno_core::report::timestamp;
use zveno_core::{t, tf};

use eframe::egui;
use zveno_core::capture::Phase;

use super::{Request, Zveno, theme};
use crate::capture::{
    Selection, Status, Totals,
    echo::Method,
    pcm,
    sources::{self, Inventory, InventoryError, Kind, Source, Warning},
};
use crate::speech::Config;

pub(super) const GPU_KEY: &str = "acceleration_transcription";
pub(super) const ECHO_KEY: &str = "echo_micro";
pub(super) const SPEECH_KEY: &str = "langue_transcription";
fn gpu_label() -> &'static str {
    t!(
        "Accélérer la transcription avec Vulkan",
        "Speed up transcription with Vulkan"
    )
}

/// Réglages de la transcription. Rien ne démarre sans le bouton de confirmation.
pub(super) struct Transcription {
    pub(super) config: Option<Config>,
    pub(super) gpu_available: bool,
}

impl Transcription {
    pub(super) fn new(
        mut config: Option<Config>,
        preference: Option<&str>,
        language: Option<&str>,
    ) -> Self {
        let gpu_available = config
            .as_ref()
            .is_some_and(|c| c.gpu || c.gpu_program().is_some());
        if let Some(c) = &mut config {
            // Jamais choisie : la langue parlée est supposée être celle de l'application.
            c.english = language.and_then(Lang::from_key).unwrap_or_else(lang::lang) == Lang::En;
            c.gpu = match preference {
                Some("gpu") => gpu_available,
                Some("cpu") => false,
                _ => c.gpu,
            };
        }
        Self {
            config,
            gpu_available,
        }
    }

    /// Modèle de transcription trouvé.
    pub(super) fn model(&self) -> Option<&std::path::PathBuf> {
        self.config.as_ref().map(|c| &c.model)
    }

    fn setup(&self) -> Setup {
        Setup {
            config: self.config.clone(),
            ..Setup::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Setup {
    pending: Option<Receiver<Result<Inventory, InventoryError>>>,
    inventory: Option<Result<Inventory, InventoryError>>,
    mic: Option<Source>,
    monitor: Option<Source>,
    /// Transcription des deux pistes, dès que le modèle est installé.
    pub(super) config: Option<Config>,
}

pub(super) struct Starting {
    selection: Selection,
    config: Config,
    cancelled: bool,
    resume: bool,
}

impl Setup {
    pub(super) fn refresh(&mut self) {
        let (send, receive) = mpsc::sync_channel(1);
        self.pending = Some(receive);
        self.inventory = None;
        self.mic = None;
        self.monitor = None;
        std::thread::spawn(move || {
            let _ = send.send(sources::probe());
        });
    }

    /// Inventaire reçu sans dessiner (essai A05 automatisé).
    pub(super) fn poll_inventory(&mut self) {
        if let Some(pending) = &self.pending
            && let Ok(result) = pending.try_recv()
        {
            self.pending = None;
            if let Ok(inventory) = &result {
                (self.mic, self.monitor) = defaults(inventory);
            }
            self.inventory = Some(result);
        }
    }

    fn fields(&mut self, ui: &mut egui::Ui) {
        if let Some(pending) = &self.pending {
            self.inventory = Some(match pending.try_recv() {
                Ok(result) => result,
                Err(TryRecvError::Disconnected) => Err(InventoryError::ServiceUnavailable),
                Err(TryRecvError::Empty) => {
                    ui.label(t!("Recherche des sources…", "Looking for sources…"));
                    ui.ctx().request_repaint_after(Duration::from_millis(80));
                    return;
                }
            });
            self.pending = None;
            if let Some(Ok(inventory)) = &self.inventory {
                (self.mic, self.monitor) = defaults(inventory);
            }
        }
        let p = theme::palette(ui.ctx());
        let mut again = false;
        match &self.inventory {
            Some(Ok(inventory)) => {
                choose(
                    ui,
                    "Microphone",
                    inventory,
                    &mut self.mic,
                    false,
                    t!(
                        "Le bouton muet de la visio ne coupe pas ce micro. Utilisez Pause.",
                        "The meeting app's mute button does not mute this microphone. Use Pause."
                    ),
                );
                let scope = self.monitor.as_ref().and_then(sources::monitor_scope);
                choose(
                    ui,
                    t!("Son de l’ordinateur", "Computer audio"),
                    inventory,
                    &mut self.monitor,
                    true,
                    scope.as_deref().unwrap_or_default(),
                );
                if let Some(monitor) = &self.monitor {
                    for warning in sources::warnings(inventory, monitor) {
                        // Micros aux noms proches : le port est déjà dans la liste.
                        if let Warning::DefaultSinkMoved { .. } = warning {
                            ui.colored_label(
                                p.accent,
                                t!(
                                    "Ce n’est pas la sortie audio utilisée par défaut.",
                                    "This is not the default audio output."
                                ),
                            );
                        }
                    }
                }
                if self.mic.is_none() || self.monitor.is_none() {
                    again = true;
                }
            }
            Some(Err(_)) => {
                ui.colored_label(
                    p.signal,
                    t!(
                        "Sources indisponibles. Vérifiez pactl et le serveur audio.",
                        "Sources unavailable. Check pactl and the audio server."
                    ),
                );
                again = true;
            }
            None => {}
        }
        if let Some(config) = &mut self.config {
            ui.add_space(6.0);
            spoken(ui, &mut config.english);
        }
        if again && ui.small_button(t!("Actualiser", "Refresh")).clicked() {
            self.refresh();
        }
    }

    pub(super) fn selection(&self) -> Option<Selection> {
        let inventory = self.inventory.as_ref()?.as_ref().ok()?;
        Some(Selection {
            mic: self.mic.clone()?,
            monitor: self.monitor.clone()?,
            default_sink: inventory.default_sink.clone(),
        })
    }
}

/// Langue parlée en réunion, indépendante de celle de l'application.
fn spoken(ui: &mut egui::Ui, english: &mut bool) -> bool {
    let before = *english;
    ui.horizontal_wrapped(|ui| {
        ui.label(t!("Langue parlée", "Spoken language"));
        ui.selectable_value(english, false, Lang::Fr.name());
        ui.selectable_value(english, true, Lang::En.name());
    });
    *english != before
}

/// Proposer le micro par défaut et le moniteur de la sortie par défaut. Choix visible,
/// modifiable, et seul le bouton de confirmation ouvre les lecteurs.
fn defaults(inventory: &Inventory) -> (Option<Source>, Option<Source>) {
    let mic = inventory
        .sources
        .iter()
        .find(|s| s.kind == Kind::Microphone && inventory.default_source.as_ref() == Some(&s.name))
        .cloned();
    let monitor = inventory
        .sources
        .iter()
        .find(|s| {
            matches!(&s.kind, Kind::Monitor { sink } if inventory.default_sink.as_ref() == Some(sink))
        })
        .cloned();
    (mic, monitor)
}

fn choose(
    ui: &mut egui::Ui,
    label: &str,
    inventory: &Inventory,
    selected: &mut Option<Source>,
    monitor: bool,
    hint: &str,
) {
    let p = theme::palette(ui.ctx());
    ui.add_space(4.0);
    ui.label(egui::RichText::new(label).small().color(p.muted));
    // Les appareils où rien n'est branché restent choisissables, mais en fin de liste.
    let (plugged, unplugged) = inventory.listed(monitor);
    if plugged.is_empty() && unplugged.is_empty() {
        ui.colored_label(
            p.signal,
            t!(
                "Aucune source disponible pour cette piste.",
                "No source available for this track."
            ),
        );
        return;
    }
    let response = egui::ComboBox::from_id_salt(label)
        .width(ui.available_width())
        .truncate()
        .selected_text(selected.as_ref().map_or(t!("Choisir…", "Choose…"), device))
        .show_ui(ui, |ui| {
            for (source, absent) in plugged
                .iter()
                .map(|s| (*s, false))
                .chain(unplugged.iter().map(|s| (*s, true)))
            {
                let mut text = match &source.active_port {
                    Some(port) => format!("{} · {port}", device(source)),
                    None => device(source).to_owned(),
                };
                if absent {
                    text.push_str(t!(" · rien de branché", " · nothing plugged in"));
                }
                ui.selectable_value(selected, Some(source.clone()), text)
                    .on_hover_text(&source.name);
            }
        })
        .response
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if let Some(source) = selected {
        response.on_hover_text(format!("{hint}\n{}", source.name).trim());
    }
}

/// Nom d'appareil sans le préfixe technique des moniteurs.
fn device(source: &Source) -> &str {
    let name = source.description.as_str();
    name.strip_prefix("Monitor of ").unwrap_or(name)
}

impl Zveno {
    pub(super) fn transcription_settings(&mut self, ui: &mut egui::Ui) {
        let hint = if !self.transcription.gpu_available {
            t!(
                "Le moteur zveno-whisper-vk manque à côté de zveno-whisper. La transcription reste disponible sur le processeur.",
                "The zveno-whisper-vk engine is missing next to zveno-whisper. Transcription still works on the processor."
            )
        } else {
            t!(
                "Ces choix s’appliquent aux prochains enregistrements.",
                "These choices apply to future recordings."
            )
        };
        theme::section(ui, t!("Transcription locale", "Local transcription"), hint);
        if let Some(config) = &mut self.transcription.config
            && spoken(ui, &mut config.english)
        {
            let english = config.english;
            self.speech_language(english);
        }
        let mut gpu = self.transcription.config.as_ref().is_some_and(|c| c.gpu);
        if theme::checkbox(ui, self.transcription.gpu_available, &mut gpu, gpu_label()).changed()
            && let Some(config) = &mut self.transcription.config
        {
            config.gpu = gpu;
            let choice = if gpu { "gpu" } else { "cpu" };
            self.speech_gpu_pref = Some(choice.into());
            self.save_preference(GPU_KEY, choice);
        }
        if self.transcription.gpu_available
            && let Some(config) = self.transcription.config.clone()
        {
            // Pendant une capture, la mesure prendrait le processeur à la transcription.
            let idle = self.recorder.status().phase == Phase::Idle;
            self.speech_speed.show(
                ui,
                idle,
                t!(
                    "Transcrit une même phrase fictive avec les deux moteurs (environ 30 s).",
                    "Transcribes the same fictional sentence with both engines (about 30 s)."
                ),
                move || crate::speech::measure_speed(&config).ok(),
            );
        }
        self.echo_settings(ui);
        self.speech_setup(ui);
    }

    /// Méthodes gardées le temps de les comparer en réunion réelle.
    fn echo_settings(&mut self, ui: &mut egui::Ui) {
        let before = self.recorder.echo;
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("Écho sans casque", "Echo without headphones"));
            for method in Method::ALL {
                let name = match method {
                    Method::Sonora => t!("Classique", "Classic"),
                    Method::Dtln => t!("Petit modèle IA", "Small AI model"),
                    Method::Off => t!("Aucun traitement", "No processing"),
                };
                ui.selectable_value(&mut self.recorder.echo, method, name);
            }
            theme::help(
                ui,
                t!(
                    "Retire de votre micro la voix des participants qui sort des haut-parleurs. Le petit modèle IA garde mieux votre voix quand vous parlez en même temps, mais calcule davantage. « Aucun traitement » garde le son brut, pour comparer. Le choix vaut pour le prochain enregistrement. Tout reste sur cet ordinateur.",
                    "Removes the participants’ voices, played by the speakers, from your microphone. The small AI model keeps your voice better when you talk at the same time, but computes more. “No processing” keeps the raw sound, to compare. The choice applies to the next recording. Everything stays on this computer."
                ),
            );
        });
        if self.recorder.echo != before {
            self.save_preference(ECHO_KEY, self.recorder.echo.key());
        }
    }

    /// Retient la langue parlée pour les prochaines captures.
    fn speech_language(&mut self, english: bool) {
        if let Some(config) = &mut self.transcription.config {
            config.english = english;
        }
        let key = if english { Lang::En } else { Lang::Fr }.key();
        self.speech_lang_pref = Some(key.into());
        self.save_preference(SPEECH_KEY, key);
    }

    /// B01 · État publié pour l'icône de la barre du haut.
    pub fn tray_state(&self) -> crate::tray::TrayState {
        use crate::tray::TrayPhase;
        let phase = match self.recorder.status().phase {
            Phase::Idle => TrayPhase::Idle,
            Phase::Paused => TrayPhase::Paused,
            _ => TrayPhase::Active,
        };
        crate::tray::TrayState {
            phase,
            note: self.open.is_some() && self.closing.is_none(),
        }
    }

    /// B01 · Clic reçu de l'icône. Enregistrer et reprendre ouvrent la confirmation des
    /// sources : rien ne démarre sans elle.
    /// Ouvre la fenêtre de choix des sources. Rien ne démarre avant sa confirmation.
    pub(super) fn open_capture_prompt(&mut self) {
        if self.closing.is_none() && self.starting.is_none() {
            self.capture_prompt = true;
            self.setup = self.transcription.setup();
            self.setup.refresh();
        }
    }

    /// Arrête la capture et ferme le choix des sources. `report` : garder le bilan par piste
    /// à lire (arrêt demandé par l'utilisateur), pas à la fermeture du carnet.
    pub(super) fn stop_capture(&mut self, report: bool) {
        self.capture_prompt = false;
        self.setup = Setup::default();
        if let Some(start) = &mut self.starting {
            start.cancelled = true;
        }
        self.recorder.stop(report);
    }

    /// Nouvelle note, titrée si besoin, puis choix des sources quand aucune capture n'est en
    /// cours. Renvoie `false` si la note ouverte ne peut pas être quittée.
    pub(super) fn prepare_note(&mut self, title: Option<String>) -> bool {
        if !self.can_switch() {
            return false;
        }
        self.new_note();
        if let Some(title) = title {
            self.set_title(title, Instant::now());
        }
        if self.recorder.status().phase == Phase::Idle {
            self.open_capture_prompt();
        }
        true
    }

    /// B01 · Ajoute en fin de note l'instant de la capture, pour le retrouver ensuite.
    pub fn mark_moment(&mut self, now: Instant) {
        let status = self.recorder.status();
        if status.phase == Phase::Idle {
            return;
        }
        let Some(open) = &self.open else { return };
        let at = timestamp(status.elapsed.as_millis() as u64);
        let mut text = open.draft.text().to_owned();
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&tf!(
            "Moment marqué à {at} de la capture\n",
            "Moment marked at {at} of the recording\n"
        ));
        self.edit(text, now);
    }

    pub fn tray_command(&mut self, command: crate::tray::TrayCommand, ctx: &egui::Context) {
        use crate::tray::TrayCommand;
        let show = || super::window::show(ctx);
        let phase = self.recorder.status().phase;
        match command {
            TrayCommand::Open => show(),
            TrayCommand::Record | TrayCommand::Resume => {
                let allowed = match command {
                    TrayCommand::Record => phase == Phase::Idle && self.open.is_some(),
                    _ => phase == Phase::Paused,
                };
                if allowed {
                    self.open_capture_prompt();
                }
                show();
            }
            TrayCommand::Pause if phase == Phase::Active => self.recorder.pause(),
            TrayCommand::Mark if phase == Phase::Active => self.mark_moment(Instant::now()),
            TrayCommand::Stop if phase != Phase::Idle => {
                self.stop_capture(true);
                // La fin du traitement et son bilan se suivent dans la fenêtre.
                show();
            }
            TrayCommand::Quit => {
                self.quit();
                show();
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
        ctx.request_repaint();
    }

    pub(super) fn capture_controls(&mut self, ui: &mut egui::Ui, status: &Status) {
        let p = theme::palette(ui.ctx());
        if self.starting.is_some() {
            ui.label(t!("Préparation de la sauvegarde…", "Preparing to save…"));
            return;
        }
        if status.phase != Phase::Idle || status.closing {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        if status.phase == Phase::Idle {
            if status.closing || self.recorder.draining() {
                // Son encore en attente de transcription : 20 ms par bloc, piste la plus chargée.
                let left = status
                    .totals
                    .iter()
                    .map(|t| t.speech_pending)
                    .max()
                    .unwrap_or(0)
                    / 50;
                ui.label(if left >= 5 {
                    tf!(
                        "Transcription de la fin · encore {} min {:02} s de son",
                        "Transcribing the end · {} min {:02} s of audio left",
                        left / 60,
                        left % 60
                    )
                } else if status.transcribing && status.closing {
                    t!("Fin de la transcription…", "Finishing transcription…").into()
                } else {
                    t!("Fermeture des pistes…", "Closing the tracks…").into()
                });
                return;
            }
            if let Some(ending) = &self.ending {
                ui.ctx().request_repaint_after(Duration::from_millis(250));
                let Some(error) = ending.error.clone() else {
                    ui.label(t!("Finalisation…", "Finalizing…"));
                    return;
                };
                ui.colored_label(p.signal, t!("Fin non enregistrée", "End not saved"))
                    .on_hover_text(tf!(
                        "{error}. Le verbatim déjà écrit est conservé. Zveno réessaie seul.", "{error}. The transcript already written is kept. Zveno will retry by itself."
                    ));
                if ui.button(t!("Réessayer", "Try again")).clicked() {
                    self.retry_ending();
                }
                return;
            }
            // « Enregistrer » seul se confondait avec l'état de sauvegarde voisin.
            let label = if ui.available_width() > 360. {
                t!("     Enregistrer la réunion", "     Record meeting")
            } else {
                t!("     Enregistrer", "     Record")
            };
            let record = ui
                .add_enabled(
                    self.open.is_some() && !self.capture_prompt && self.closing.is_none(),
                    egui::Button::new(egui::RichText::new(label).color(p.ink))
                        .fill(p.side)
                        .corner_radius(14.0)
                        .min_size(egui::vec2(0.0, 28.0)),
                )
                .on_hover_text(t!(
                    "Choisir le micro et le son de l'ordinateur, puis démarrer",
                    "Choose the microphone and computer audio, then start"
                ));
            let dot = if record.enabled() { p.signal } else { p.muted };
            ui.painter()
                .circle_filled(record.rect.left_center() + egui::vec2(16.0, 0.0), 4.0, dot);
            if record.clicked() {
                self.open_capture_prompt();
            }
            return;
        }
        if ui.button(t!("Arrêter", "Stop")).clicked() {
            self.stop_capture(true);
            return;
        }
        match status.phase {
            Phase::Active if ui.button("Pause").clicked() => self.recorder.pause(),
            Phase::Paused
                if ui
                    .add_enabled(
                        !status.closing && !self.capture_prompt,
                        egui::Button::new(t!("Reprendre…", "Resume…")),
                    )
                    .clicked() =>
            {
                self.open_capture_prompt();
            }
            _ => {}
        }
        let elapsed = timestamp(status.elapsed.as_millis() as u64);
        let label = match status.phase {
            Phase::Starting => t!("Vérification…", "Checking…"),
            Phase::Paused => t!("En pause", "Paused"),
            _ => t!("Enregistrement", "Recording"),
        };
        let color = if status.phase == Phase::Active {
            p.signal
        } else {
            p.ink
        };
        ui.colored_label(color, format!("{label}  {elapsed}"));
    }

    pub(super) fn capture_window(&mut self, ctx: &egui::Context) {
        if !self.capture_prompt || self.open.is_none() {
            return;
        }
        let p = theme::palette(ctx);
        let resume = self.recorder.status().phase == Phase::Paused;
        let mut cancel = false;
        let mut confirm = None;
        egui::Window::new(if resume {
            t!("Reprendre l’enregistrement", "Resume recording")
        } else {
            t!("Nouvel enregistrement", "New recording")
        })
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .collapsible(false)
        .resizable(false)
        .default_width(360.0)
        .show(ctx, |ui| {
            ui.set_width(360.0_f32.min(ctx.content_rect().width() - 64.0));
            egui::ScrollArea::vertical()
                .max_height((ctx.content_rect().height() - 170.0).max(100.0))
                .show(ui, |ui| {
                    self.setup.fields(ui);
                    if self.setup.config.is_none() {
                        // Modèle absent : l'installer d'ici, sans quitter la fenêtre.
                        ui.add_space(8.0);
                        if self.speech_setup(ui) {
                            self.setup.config = self.transcription.config.clone();
                        }
                    }
                });
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new(t!(
                    "Rien n’est envoyé. Aucun fichier audio n’est créé.",
                    "Nothing is sent. No audio file is created."
                ))
                .small()
                .color(p.muted),
            );
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                cancel = ui
                    .button(if resume {
                        t!("Rester en pause", "Stay paused")
                    } else {
                        t!("Annuler", "Cancel")
                    })
                    .clicked();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let selection = self.setup.selection();
                    let label = if resume {
                        t!("Reprendre", "Resume")
                    } else {
                        t!("Démarrer", "Start recording")
                    };
                    if ui
                        .add_enabled(
                            selection.is_some() && self.ending.is_none(),
                            egui::Button::new(egui::RichText::new(label).color(p.paper))
                                .fill(p.accent),
                        )
                        .clicked()
                    {
                        confirm = selection;
                    }
                });
            });
        });
        if cancel
            || ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.refuse_capture();
        } else if let Some(selection) = confirm {
            self.start_capture(selection, resume);
        }
    }

    /// Ouvre les lecteurs après confirmation, avec la transcription si son modèle est installé.
    pub(super) fn start_capture(&mut self, selection: Selection, resume: bool) {
        {
            // Rouvrir la séance avant la fin de la précédente croiserait les deux écritures.
            if self.starting.is_some() || self.ending.is_some() {
                return;
            }
            self.capture_prompt = false;
            let plan = if let Some(config) = self.setup.config.take() {
                let Some(entry) = self
                    .entries
                    .iter()
                    .find(|e| Some(&e.id) == self.open_note())
                else {
                    return;
                };
                Some((entry.session.clone(), config))
            } else {
                None
            };
            self.setup = Setup::default();
            if let Some((session, config)) = plan {
                if self
                    .transcription
                    .config
                    .as_ref()
                    .is_some_and(|c| c.english != config.english)
                {
                    self.speech_language(config.english);
                }
                if let Err(e) = self.send(Request::ReopenSession(session.clone())) {
                    self.errors.push(e);
                    return;
                }
                self.starting = Some(Starting {
                    selection,
                    config,
                    cancelled: false,
                    resume,
                });
                self.capture_session = Some(session);
            } else {
                if !resume {
                    self.consent.started();
                }
                self.recorder.confirm(selection, None);
            }
            self.focus = true;
        }
    }

    /// Ne pas ouvrir les pistes avant confirmation du témoin durable. Une fermeture
    /// ou un changement de note pendant l'attente annule le démarrage.
    pub(super) fn capture_marked(
        &mut self,
        session: zveno_core::SessionId,
        result: Result<u64, String>,
    ) {
        let Some(start) = self.starting.take() else {
            return;
        };
        let position = match result {
            Ok(ms) => std::time::Duration::from_millis(ms),
            Err(e) => {
                self.errors
                    .push(tf!("Capture refusée · {e}", "Recording refused · {e}"));
                if !start.resume {
                    self.capture_session = None;
                }
                return;
            }
        };
        self.invalidate_report(&session);
        if start.cancelled || self.current_session() != Some(&session) || self.closing.is_some() {
            if !start.resume {
                self.finish_capture(false);
            }
            return;
        }
        if !start.resume {
            self.verbatim.confirmed = 0;
            self.verbatim.rejected = 0;
            self.consent.started();
        }
        self.recorder
            .confirm(start.selection, Some((session, start.config, position)));
    }

    /// Capture arrêtée, son transcrit et verbatim écrit : la séance est terminée, ce qui
    /// permet sa synthèse. Une nouvelle capture la rouvrira.
    pub(super) fn end_finished_session(&mut self) {
        self.finish_capture(true);
    }

    pub(super) fn finish_capture(&mut self, generate: bool) {
        if self.starting.is_some() || self.verbatim.error.is_some() {
            return;
        }
        if self.ending.is_some() {
            self.send_ending();
            return;
        }
        let Some(session) = self.capture_session.clone() else {
            return;
        };
        let status = self.recorder.status();
        if status.phase != Phase::Idle || status.closing || self.recorder.draining() {
            return;
        }
        // File vide : le dernier bilan du relais est complet, refus compris.
        self.collect_voice();
        let incomplete = self.verbatim.rejected > 0
            || status.totals.iter().any(|t| {
                t.lost > 0 || t.speech_lost > 0 || t.discarded_finals > 0 || t.decode_failures > 0
            });
        self.ending = Some(Ending {
            session,
            ended_utc_ms: super::now_ms(),
            incomplete,
            generate,
            retry_at: Some(Instant::now()),
            attempts: 0,
            error: None,
        });
        self.send_ending();
    }

    /// Envoie la fin de capture quand son échéance est atteinte. File pleine : réessai à
    /// l'image suivante.
    fn send_ending(&mut self) {
        let Some(ending) = &self.ending else { return };
        if ending.retry_at.is_none_or(|at| Instant::now() < at) {
            return;
        }
        let request = Request::FinishCapture {
            session: ending.session.clone(),
            ended_utc_ms: ending.ended_utc_ms,
            incomplete: ending.incomplete,
        };
        let sent = self.send(request).is_ok();
        if let Some(ending) = &mut self.ending
            && sent
        {
            ending.retry_at = None;
        }
    }

    /// Réessayer sans attendre la prochaine échéance.
    pub(super) fn retry_ending(&mut self) {
        if let Some(ending) = &mut self.ending
            && ending.error.take().is_some()
        {
            ending.retry_at = Some(Instant::now());
        }
    }

    /// La réunion n'est terminée, et son compte rendu lancé, qu'une fois la fin écrite.
    pub(super) fn capture_finished(
        &mut self,
        session: &zveno_core::SessionId,
        result: Result<(), String>,
        now: Instant,
    ) {
        let Some(ending) = self.ending.as_mut().filter(|e| &e.session == session) else {
            return;
        };
        if let Err(error) = result {
            let wait = (5 << ending.attempts.min(4)).min(60);
            ending.attempts += 1;
            ending.retry_at = Some(now + Duration::from_secs(wait));
            ending.error = Some(error);
            return;
        }
        let generate = ending.generate;
        self.ending = None;
        self.capture_session = None;
        let note = self
            .entries
            .iter()
            .find(|e| &e.session == session)
            .map(|e| e.id.clone());
        // Fin de réunion : compte rendu écrit dans la note, sur cet ordinateur.
        if generate && let Some(note) = note {
            self.start_report(session.clone(), note);
        }
    }

    /// Une capture écrit encore dans cette séance.
    pub(super) fn capturing_into(&self, session: &zveno_core::SessionId) -> bool {
        self.capture_session.as_ref() == Some(session)
    }

    /// Fermer le dialogue sans ouvrir de lecteur, y compris au retour de veille.
    pub fn refuse_capture(&mut self) {
        self.capture_prompt = false;
        self.setup = Setup::default();
        self.captures_refused += 1;
        self.focus = true;
    }
}

/// C19 · Fin de capture en attente de confirmation par la base.
pub(super) struct Ending {
    session: zveno_core::SessionId,
    ended_utc_ms: i64,
    incomplete: bool,
    generate: bool,
    /// Prochain envoi. `None` : envoyé, confirmation attendue.
    retry_at: Option<Instant>,
    attempts: u32,
    pub(super) error: Option<String>,
}

fn tracks() -> [&'static str; 2] {
    [t!("Micro", "Microphone"), t!("Sortie", "Output")]
}

fn report(ui: &mut egui::Ui, status: &Status) {
    ui.label(tf!(
        "Durée active · {} ms",
        "Active time · {} ms",
        status.elapsed.as_millis()
    ));
    for (name, stats) in tracks().into_iter().zip(&status.totals) {
        ui.separator();
        let received = stats.received * 20;
        let delta = i128::from(received) - status.elapsed.as_millis() as i128;
        ui.strong(tf!(
            "{name} · {received} ms reçues ({delta:+} ms)",
            "{name} · {received} ms received ({delta:+} ms)"
        ));
        ui.label(tf!(
            "{} ms converties · {} ms perdues · jusqu’à {} ms à convertir",
            "{} ms converted · {} ms lost · up to {} ms to convert",
            stats.converted * 20,
            stats.lost * 20,
            stats.max_pending * 20
        ));
        if stats.max_speech_pending > 0 || stats.speech_lost > 0 {
            ui.label(tf!(
                "Jusqu’à {} ms à transcrire · {} ms refusées",
                "Up to {} ms to transcribe · {} ms refused",
                stats.max_speech_pending * 20,
                stats.speech_lost * 20
            ));
        }
        if stats.speech_reserved > 0 {
            ui.label(tf!(
                "Forte charge · {} s gardées dans le tampon compact",
                "High load · {} s kept in the compact buffer",
                stats.speech_reserved / 50
            ));
        }
        if stats.quiet_skipped > 0 {
            ui.label(tf!(
                "{:.1} s de silence écartées avant transcription",
                "{:.1} s of silence skipped before transcription",
                stats.quiet_skipped as f64 / 50.0
            ));
        }
        if let Some(delay) = stats.max_speech_delay {
            ui.label(tf!(
                "De la parole à la fin du décodage · au plus {} ms",
                "From speech to end of decoding · at most {} ms",
                delay.as_millis()
            ));
        }
    }
    ui.separator();
    ui.small(t!("L’écart compare le son reçu à la durée hors pauses. Les pics incluent le bloc en traitement. Pour mesurer la dérive, comparez les repères communs aux deux pistes.", "The difference compares received audio with elapsed time, pauses excluded. Peaks include the block being processed. To measure drift, compare markers common to both tracks."));
}

pub(super) fn indicators(ui: &mut egui::Ui, status: &Status, recorder: &crate::capture::Recorder) {
    let p = theme::palette(ui.ctx());
    if let Some(reason) = status.reason {
        ui.colored_label(p.signal, reason);
    }
    if status.phase == Phase::Idle && !status.report {
        return;
    }
    if status.totals.iter().any(|t| t.cpu_fallback) {
        ui.colored_label(
            p.signal,
            t!(
                "Vulkan indisponible · transcription sur le processeur",
                "Vulkan unavailable · transcribing on the processor"
            ),
        );
    }
    for (i, stats) in status.totals.iter().enumerate() {
        let name = tracks()[i];
        if let Some(delay) = status.waiting[i] {
            ui.colored_label(
                p.signal,
                tf!(
                    "{name} · bloc attendu depuis {:.2} s",
                    "{name} · waiting for a block for {:.2} s",
                    delay.as_secs_f32()
                ),
            );
        } else if let Some((at, delay)) = stats.worst_delay {
            ui.colored_label(
                p.signal,
                tf!(
                    "{name} · retards de plus de 1 s · {} au total · maximum {:.2} s à {:.2} s", "{name} · delays over 1 s · {} in total · longest {:.2} s at {:.2} s",
                    stats.delays, delay.as_secs_f32(), at.as_secs_f32()
                ),
            ).on_hover_text(t!("Une livraison tardive peut être rattrapée. Les pertes confirmées sont comptées séparément.", "A late delivery can be caught up. Confirmed losses are counted separately."));
        }
        if let Some((at, why)) = stats.speech_error {
            ui.colored_label(
                p.signal,
                tf!(
                    "{name} · {why} à {:.1} s · {} ms refusées · {} échecs de décodage · {} segments écartés", "{name} · {why} at {:.1} s · {} ms refused · {} decoding failures · {} segments discarded",
                    at.as_secs_f32(),
                    stats.speech_lost * 20, stats.decode_failures, stats.discarded_finals
                ),
            );
        }
        if let Some((at, cause)) = stats.interruption {
            ui.colored_label(
                p.signal,
                tf!(
                    "{name} · {cause} à {:.1} s",
                    "{name} · {cause} at {:.1} s",
                    at.as_secs_f32()
                ),
            );
        }
        if let Some((at, loss)) = stats.last_gap {
            let why = match loss {
                pcm::Loss::Driver => t!("trou du pilote", "driver gap"),
                pcm::Loss::Full => t!("tampon plein", "buffer full"),
                pcm::Loss::Invalid => t!("bloc invalide", "invalid block"),
                pcm::Loss::Closed => t!("convertisseur arrêté", "converter stopped"),
            };
            ui.colored_label(
                p.signal,
                tf!(
                    "{name} · {} ms perdues · dernier incident à {:.2} s ({why})",
                    "{name} · {} ms lost · last incident at {:.2} s ({why})",
                    stats.lost * 20,
                    at.as_secs_f32()
                ),
            );
        }
    }
    if status.phase == Phase::Active && status.missing.contains(&true) {
        ui.label(t!("Une seule piste reste active. Mettez en pause puis reprenez pour choisir les deux sources.", "Only one track is still active. Pause, then resume to choose both sources."));
    }
    if status.phase == Phase::Active || status.report {
        ui.horizontal_wrapped(|ui| {
            if status.phase == Phase::Active {
                for (i, name) in tracks().into_iter().enumerate() {
                    let stats = &status.totals[i];
                    ui.label(egui::RichText::new(name).small().color(p.muted));
                    if status.missing[i] {
                        let text = t!("interrompu", "interrupted");
                        ui.label(egui::RichText::new(text).small().color(p.signal));
                    } else {
                        let db = status.levels[i].map(|peak| 20.0 * peak.log10());
                        let mut detail = match db {
                            Some(v) if v.is_finite() => format!("{v:.0} dBFS"),
                            Some(_) => "Silence".into(),
                            None => t!("En attente", "Waiting").into(),
                        };
                        if let Some(delay) = stats.speech_delay {
                            detail.push_str(&tf!(
                                "\nTexte affiché {:.1} s après la parole",
                                "\nText shown {:.1} s after speech",
                                delay.as_secs_f32()
                            ));
                        }
                        super::devices::bars(ui, egui::vec2(96.0, 14.0), db).on_hover_text(detail);
                    }
                    ui.add_space(10.0);
                }
                // Son reçu, pas encore converti : 20 ms par bloc, piste la plus chargée.
                let most = |f: fn(&Totals) -> u64| status.totals.iter().map(f).max();
                let queue = most(|t| t.pending()).unwrap_or_default();
                let full = queue as f32 / pcm::CAPACITY as f32;
                ui.label(
                    egui::RichText::new(t!("File", "Queue"))
                        .small()
                        .color(p.muted),
                );
                super::devices::bars(ui, egui::vec2(48.0, 14.0), Some(full * 60.0 - 60.0))
                    .on_hover_text(tf!(
                        "{} ms sur {} en attente. Son en mémoire uniquement : un arrêt brutal le perd.",
                        "{} ms of {} waiting. Audio in memory only: a crash loses it.",
                        queue * 20,
                        pcm::CAPACITY * 20
                    ));
                if status.transcribing {
                    ui.add_space(10.0);
                    let late = most(|t| t.speech_pending).unwrap_or_default() / 50;
                    ui.label(
                        egui::RichText::new(tf!("À transcrire {late} s", "To transcribe {late} s"))
                            .small()
                            .color(if late >= 10 { p.signal } else { p.muted }),
                    )
                    .on_hover_text(t!(
                        "Parole pas encore transcrite. Un retard court est normal.",
                        "Speech not transcribed yet. A short delay is normal."
                    ));
                }
            }
            if status.report && !status.closing {
                ui.menu_button(t!("Détails par piste", "Details by track"), |ui| {
                    report(ui, status)
                });
                if ui
                    .small_button(t!("Masquer le bilan", "Hide report"))
                    .clicked()
                {
                    recorder.stop(false);
                }
            }
        });
    }
}

impl Zveno {
    pub(super) fn recovery_banner(&self, ui: &mut egui::Ui) {
        let Some(info) = self.current_session().and_then(|s| self.recovered.get(s)) else {
            return;
        };
        if self.browsing() || self.devices.visible {
            return;
        }
        let p = theme::palette(ui.ctx());
        theme::banner(ui, "reprise-capture", p.signal.gamma_multiply(0.14), |ui| {
            ui.strong(t!(
                "Capture interrompue ou incomplète · verbatim à vérifier",
                "Recording interrupted or incomplete · check the transcript"
            ));
            ui.label(t!("Une partie de la réunion peut manquer. Le son et le texte en attente ne survivent pas à un arrêt brutal. Durée manquante inconnue.", "Part of the meeting may be missing. Audio and text still waiting do not survive a crash. Missing duration unknown."));
            ui.horizontal_wrapped(|ui| {
                for (i, name) in [t!("Micro", "Microphone"), t!("Sortie", "Output")]
                    .iter()
                    .enumerate()
                {
                    let endpoint = info.last_end_ms[i]
                        .map(|ms| {
                            tf!(
                                " · repère maximal {} min {:02} s",
                                " · last marker {} min {:02} s",
                                ms / 60000,
                                ms / 1000 % 60
                            )
                        })
                        .unwrap_or_default();
                    ui.small(tf!(
                        "{name} · {} segments confirmés à la reprise{endpoint}",
                        "{name} · {} segments confirmed on recovery{endpoint}",
                        info.confirmed[i]
                    ));
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vulkan_visible_dans_audio_et_retenu_sans_activer_la_capture() {
        use crate::storage::Store;
        use crate::ui::settings::SettingsTab;

        let dir = crate::testing::temp_dir("vulkan");
        let (mut store, book) = Store::open(&dir).unwrap();
        store.set_preference("acceleration", "cpu").unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        zveno.set_settings_tab(SettingsTab::Audio);
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let frame = |zveno: &mut Zveno, events| {
            let out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    zveno.settings_page(ui, true);
                },
            );
            let pos = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == gpu_label() => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            });
            out.drop_without_applying_deltas();
            pos.expect("case Vulkan dans Audio, même sans modèle")
        };
        zveno.transcription = Transcription::new(None, None, None);
        frame(&mut zveno, vec![]);
        let config = Config {
            program: dir.join("whisper"),
            model: dir.join("modele"),
            gpu: false,
            english: false,
        };
        std::fs::write(dir.join("whisper-vk"), []).unwrap();
        zveno.transcription = Transcription::new(Some(config.clone()), None, None);
        let pos = frame(&mut zveno, vec![]);
        for pressed in [true, false] {
            frame(
                &mut zveno,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        assert!(zveno.transcription.setup().config.unwrap().gpu);
        assert_eq!(zveno.recorder.status().phase, Phase::Idle);
        drop(zveno.shutdown());
        let (store, _) = Store::open(&dir).unwrap();
        assert_eq!(
            store.preference("acceleration").unwrap().as_deref(),
            Some("cpu")
        );
        let pref = store.preference(GPU_KEY).unwrap();
        let setup = Transcription::new(Some(config), pref.as_deref(), None).setup();
        assert!(setup.config.unwrap().gpu);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn methode_contre_l_echo_choisie_dans_audio_et_retenue() {
        use crate::storage::Store;
        use crate::ui::settings::SettingsTab;

        let dir = crate::testing::temp_dir("echo-choix");
        let (store, book) = Store::open(&dir).unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        assert_eq!(zveno.recorder.echo, Method::Sonora);
        zveno.set_settings_tab(SettingsTab::Audio);
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let frame = |zveno: &mut Zveno, events| {
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| zveno.settings_page(ui, true));
            let pos = out.shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Petit modèle IA" => {
                    Some(t.visual_bounding_rect().center())
                }
                _ => None,
            });
            out.drop_without_applying_deltas();
            pos.expect("choix visible dans Audio")
        };
        frame(&mut zveno, vec![]);
        let pos = frame(&mut zveno, vec![]);
        for pressed in [true, false] {
            let click = egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            frame(&mut zveno, vec![egui::Event::PointerMoved(pos), click]);
        }
        assert_eq!(zveno.recorder.echo, Method::Dtln);
        drop(zveno.shutdown());
        let (store, book) = Store::open(&dir).unwrap();
        let mut zveno = Zveno::new(store, book, || {});
        assert_eq!(zveno.recorder.echo, Method::Dtln);
        drop(zveno.shutdown());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn panneau_epure_langue_visible_sans_nom_technique() {
        let inventory = sources::parse_inventory(
            br#"{"server_name":"test","server_version":"1","default_source_name":"alsa_input.x","default_sink_name":"alsa_output.x"}"#,
            br#"[{"name":"alsa_input.x","index":1,"description":"Micro interne"},
                 {"name":"alsa_output.x.monitor","index":2,"description":"Monitor of Haut-parleur","monitor_source":"alsa_output.x"}]"#,
        )
        .unwrap();
        let (mic, monitor) = defaults(&inventory);
        let mut setup = Setup {
            inventory: Some(Ok(inventory)),
            mic,
            monitor,
            config: Some(Config {
                program: "whisper".into(),
                model: "modele".into(),
                gpu: true,
                english: false,
            }),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let out = ctx.run_ui(egui::RawInput::default(), |ui| setup.fields(ui));
        let texts: Vec<String> = out
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        out.drop_without_applying_deltas();
        for expected in ["Micro interne", "Haut-parleur", "Langue parlée", "Français"] {
            assert!(
                texts.iter().any(|t| t == expected),
                "{expected} : {texts:?}"
            );
        }
        assert!(
            !texts
                .iter()
                .any(|t| t.contains("alsa_") || t.contains("Vulkan"))
        );
        assert!(setup.selection().is_some() && setup.config.is_some());
    }

    #[test]
    fn sources_par_defaut_proposees_sans_rien_ouvrir() {
        let inventory = sources::parse_inventory(
            br#"{"server_name":"test","server_version":"1","default_source_name":"mic","default_sink_name":"hp"}"#,
            br#"[{"name":"casque","index":1,"description":"Casque"},
                 {"name":"mic","index":2,"description":"Micro"},
                 {"name":"casque.monitor","index":3,"description":"Retour casque","monitor_source":"casque-sortie"},
                 {"name":"hp.monitor","index":4,"description":"Retour HP","monitor_source":"hp"}]"#,
        )
        .unwrap();
        let (mic, monitor) = defaults(&inventory);
        assert_eq!(mic.unwrap().name, "mic");
        assert_eq!(monitor.unwrap().name, "hp.monitor");
        let mut none = inventory.clone();
        none.default_source = None;
        none.default_sink = Some("absente".into());
        assert_eq!(defaults(&none), (None, None));
    }

    #[test]
    fn bilan_affiche_les_deux_ecarts_et_distingue_retard_et_perte() {
        let ctx = egui::Context::default();
        theme::install(&ctx, Some(egui::Theme::Light));
        let recorder = crate::capture::Recorder::default();
        let mut status = recorder.status();
        status.report = true;
        status.elapsed = Duration::from_secs(2);
        status.totals[0].received = 99;
        status.totals[0].converted = 99;
        status.totals[0].quiet_skipped = 75;
        status.totals[0].cpu_fallback = true;
        status.totals[0].delays = 1;
        status.totals[0].worst_delay = Some((pcm::PERIOD, Duration::from_millis(1230)));
        status.totals[1].received = 100;
        status.totals[1].converted = 99;
        status.totals[1].lost = 1;
        status.totals[1].last_gap = Some((pcm::PERIOD, pcm::Loss::Full));
        let out = ctx.run_ui(Default::default(), |ui| {
            indicators(ui, &status, &recorder);
            report(ui, &status);
        });
        let visible = |phrase: &str| {
            out.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().contains(phrase)),
            )
        };
        assert!(visible("maximum 1.23 s"));
        assert!(visible("1.5 s de silence"));
        assert!(visible("Vulkan indisponible"));
        assert!(visible("Micro · 1980 ms reçues (-20 ms)"));
        assert!(!visible("Micro · 20 ms perdues"));
        assert!(visible("Sortie · 2000 ms reçues (+0 ms)"));
        assert!(visible("Sortie · 20 ms perdues"));
        out.drop_without_applying_deltas();
    }
}
