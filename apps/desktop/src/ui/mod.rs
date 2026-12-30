//! Fenêtre du carnet (N03) : accueil, éditeur central, aperçu local et commandes.
//!
//! Toute écriture passe par le thread de sauvegarde. L'affichage ne touche jamais la base et
//! ne bloque pas : les demandes sont non bloquantes et les accusés lus à chaque image.

use zveno_core::lang::{self, Lang};
use zveno_core::t;
mod acceleration;
mod acks;
pub mod actions;
mod agenda;
mod alerts;
pub mod appearance;
mod background;
mod calendar;
mod catchup;
pub mod clock;
mod closing;
mod consent;
mod corpus;
mod devices;
mod diagnostics;
mod dictation;
mod editor;
mod export;
mod icons;
mod links;
mod live;
pub mod markup;
mod mcp;
mod model_setup;
mod navigation;
mod palette;
pub mod preview;
mod probe;
mod provider;
mod reading;
mod recording;
mod report;
mod search;
pub mod settings;
pub mod theme;
mod toolbar;
pub mod trial;
pub mod updates;
mod verbatim;
mod visio;
pub mod window;

use std::collections::BTreeMap;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use eframe::egui;
use zveno_core::templates::Template;
use zveno_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, Draft, EditSeq, NoteId, Notebook,
    ProjectId, RevisionNumber, SaveStatus, SessionId, Visibility,
};

use crate::storage::{Ack, Acks, Erasure, Request, Saver, SendError, Store};
use crate::system::now_ms;
pub use export::ExportPanel;

/// Pause de frappe avant d'écrire une révision. Limite le nombre de révisions intermédiaires
/// relevé en N02 (une par frappe). La sauvegarde est forcée en changeant de note ou en quittant.
pub const SAVE_DELAY: Duration = Duration::from_millis(600);
/// Bloc unique d'une note manuelle. Privé par défaut : le partage est une décision explicite.
pub const BODY: &str = "corps";
pub const AUTHOR: &str = "moi";

fn editor_id() -> egui::Id {
    egui::Id::unique("zveno-editeur")
}

fn project_of(project: &Option<ProjectId>) -> String {
    project
        .as_ref()
        .map(|p| p.as_str().to_owned())
        .unwrap_or_default()
}

/// Titre déduit de la première ligne non vide, sans marques de titre.
pub fn title_of(text: &str) -> String {
    let line = text
        .lines()
        .map(|l| l.trim().trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .unwrap_or(t!("Sans titre", "Untitled"));
    line.chars().take(80).collect()
}

/// Titre resté automatique, y compris « Sans titre » écrit dans une autre langue.
fn automatic(title: &str, text: &str) -> bool {
    Lang::ALL
        .into_iter()
        .any(|l| lang::with(l, || title == title_of(text)))
}

/// Jour lisible pour l'historique : « Aujourd'hui », « Hier », sinon « 17 décembre 2026 ».
pub fn friendly_day(day: &str, today: &str, yesterday: &str) -> String {
    if day == today {
        return t!("Aujourd'hui", "Today").into();
    }
    if day == yesterday {
        return t!("Hier", "Yesterday").into();
    }
    let mut parts = day.splitn(3, '-');
    match (
        parts.next(),
        parts.next().and_then(|m| m.parse::<usize>().ok()),
        parts.next(),
    ) {
        (Some(year), Some(month @ 1..=12), Some(d)) => {
            format!(
                "{} {} {year}",
                d.trim_start_matches('0'),
                clock::month(month)
            )
        }
        _ => day.to_owned(),
    }
}

fn content_of(title: &str, project: &str, text: &str) -> Content {
    let title = title.trim();
    Content {
        title: if title.is_empty() {
            title_of(text)
        } else {
            title.chars().take(200).collect()
        },
        project: ProjectId::new(project.trim()).ok(),
        blocks: vec![Block {
            id: BlockId::new(BODY).expect("identifiant fixe"),
            text: text.to_owned(),
            visibility: Visibility::Private,
        }],
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: NoteId,
    pub session: SessionId,
    pub title: String,
    pub project: String,
    pub utc_ms: i64,
    /// Décalage local enregistré avec la note, pour la classer par jour.
    pub offset_minutes: i16,
}

impl Entry {
    pub fn day(&self) -> String {
        clock::local_day(self.utc_ms, self.offset_minutes)
    }
}

/// Fermeture demandée : attendre la sauvegarde, ou confirmer une perte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closing {
    /// Sauvegarde en cours, la fenêtre se fermera à l'accusé.
    Waiting,
    /// Sauvegarde en échec : l'utilisateur choisit de rester ou de quitter sans elle.
    Failed(String),
}

struct Editor {
    id: NoteId,
    title: String,
    /// Le titre suit la première ligne tant qu'il n'a pas été modifié à la main.
    title_auto: bool,
    project: String,
    draft: Draft,
    last_edit: Option<Instant>,
    sent: Option<EditSeq>,
}

impl Editor {
    fn restored(
        id: NoteId,
        title: String,
        project: String,
        text: String,
        revision: RevisionNumber,
    ) -> Self {
        Self {
            id,
            title_auto: automatic(&title, &text),
            title,
            project,
            draft: Draft::restored(text, revision),
            last_edit: None,
            sent: None,
        }
    }

    /// Titre ou projet changé : le brouillon repart à la sauvegarde avec le même texte.
    fn touch(&mut self, now: Instant) {
        let text = self.draft.text().to_owned();
        self.edit(text, now);
    }

    fn edit(&mut self, text: String, now: Instant) {
        self.draft.edit(text);
        self.last_edit = Some(now);
    }
}

pub struct Zveno {
    saver: Option<Saver>,
    acks: Acks,
    entries: Vec<Entry>,
    // Changer de note conserve le brouillon et sa séquence, même avant l'accusé.
    others: BTreeMap<NoteId, Editor>,
    open: Option<Editor>,
    search: search::Search,
    pub show_preview: bool,
    /// L'aperçu occupe la page : sélection de l'éditeur à rendre au retour.
    reading_view: Option<Option<egui::text::CCursorRange>>,
    pub show_verbatim: bool,
    pub show_home: bool,
    compact: bool,
    restore_sidebar: bool,
    library: bool,
    /// B06 · Vue calendrier de l'agenda, à la place de « Mes notes ».
    calendar: calendar::CalendarState,
    project_filter: Option<String>,
    devices: devices::Devices,
    errors: diagnostics::Errors,
    /// C22 · Export et mesures d'affichage pour le journal.
    diagnostics: diagnostics::State,
    created: u64,
    focus: bool,
    /// Première sauvegarde confirmée depuis le lancement, pour F01.
    pub first_save: Option<Instant>,
    pub export: Option<ExportPanel>,
    /// Fenêtre « Préparer la capture » ouverte.
    pub capture_prompt: bool,
    transcription: recording::Transcription,
    setup: recording::Setup,
    verbatim: verbatim::Verbatim,
    reading: reading::Reading,
    /// E01 · Rubrique ouverte dans la page Réglages.
    settings_tab: settings::SettingsTab,
    /// Barre centrale de recherche et de questions (Ctrl+Espace, Ctrl+K).
    command_bar: palette::CommandBar,
    /// L04 · Gabarit par défaut et gabarits retenus par réunion.
    templates: reading::TemplatePrefs,
    /// S05 · Moteur de synthèse local, si `ZVENO_LLAMA` et `ZVENO_LLAMA_MODELE` sont définis.
    local: Option<std::sync::Arc<crate::inference::LocalTransport>>,
    /// B02 · Agenda lu en arrière-plan, et lien en cours de saisie dans les réglages.
    agenda: Option<crate::agenda::Watcher>,
    agenda_link: String,
    /// Séance qui reçoit la capture en cours : terminée quand tout est transcrit et écrit.
    capture_session: Option<zveno_core::SessionId>,
    /// C19 · Fin de capture demandée, pas encore confirmée par la base.
    ending: Option<recording::Ending>,
    starting: Option<recording::Starting>,
    recovered: BTreeMap<zveno_core::SessionId, crate::storage::Recovery>,
    /// Compte rendu de fin de réunion, et contexte pour réveiller l'affichage.
    report: report::State,
    /// B06 · Notes reliées aux réunions, suppression en attente de confirmation.
    links: links::State,
    /// Modèle de transcription : installation, fichier choisi, accélération enregistrée.
    speech_setup: model_setup::State,
    speech_choice: Option<std::path::PathBuf>,
    speech_gpu_pref: Option<String>,
    /// Langue parlée retenue, `None` tant qu'elle n'a pas été choisie.
    speech_lang_pref: Option<String>,
    /// Langue de l'application choisie, `None` pour suivre le système.
    language: Option<Lang>,
    /// Thème choisi, ou celui du bureau.
    appearance: egui::ThemePreference,
    repaint: Option<egui::Context>,
    agenda_status: Option<String>,
    /// Dossier de données : copie d'un export d'agenda importé, modèles téléchargés.
    pub data_dir: Option<std::path::PathBuf>,
    /// S05 · Origine du modèle local, modèle choisi, choix d'accélération et téléchargement.
    local_origin: Option<crate::inference::model::Origin>,
    local_choice: Option<std::path::PathBuf>,
    acceleration_pref: Option<String>,
    model_setup: model_setup::State,
    /// Import en cours : sélecteur ouvert, puis copie de l'export.
    agenda_import:
        Option<std::sync::mpsc::Receiver<Result<Option<crate::agenda_file::Imported>, String>>>,
    /// Accélération matérielle du moteur local : estimation en cours ou faite.
    acceleration: acceleration::State,
    speech_speed: acceleration::State,
    /// B03 · Surveillance de la capture : bandeau et notification en cas d'incident.
    watchdog: crate::capture::watchdog::Watchdog,
    /// B05 · Détection d'une visio qui ouvre le micro, et application signalée.
    visio: Option<crate::capture::meeting_apps::Watcher>,
    visio_app: Option<String>,
    /// L06 · Question sur toutes les réunions.
    corpus: corpus::Corpus,
    /// B04 · Rappel d'informer les participants.
    consent: consent::Consent,
    live: live::Live,
    mcp: mcp::State,
    actions: actions::State,
    dictation: dictation::State,
    /// L08 · Date, heure et participants copiés dans la note préparée.
    meeting_details: bool,
    /// L01 · Rattrapage des dernières minutes.
    catch_up: catchup::CatchUpState,
    updates: updates::Updates,
    recorder: crate::capture::Recorder,
    /// Captures refusées : la note manuelle continue, aucun périphérique ouvert.
    pub captures_refused: u32,
    pub closing: Option<Closing>,
    /// L'utilisateur a choisi de quitter malgré une sauvegarde en échec.
    discard_on_close: bool,
    /// B01 · Avec l'icône, fermer la fenêtre la masque : le carnet reste actif en arrière-plan
    /// (capture, sauvegarde, agenda). « Quitter » dans l'icône ferme vraiment.
    pub keep_in_background: bool,
    /// E01 · Pastilles et barre de titre dessinées par le carnet (fenêtre sans décorations).
    pub custom_window: bool,
    quitting: bool,
}

impl Zveno {
    /// `notify` réveille l'affichage après une ou plusieurs écritures, par exemple `ctx.request_repaint`.
    /// La dernière note modifiée est rouverte.
    pub fn new(store: Store, book: Notebook, notify: impl Fn() + Send + 'static) -> Self {
        let mut entries: Vec<Entry> = book
            .notes()
            .map(|(id, rev)| {
                let date = book.date(id).ok();
                Entry {
                    id: id.clone(),
                    session: book.session(id).expect("note du carnet").clone(),
                    title: rev.content().title.clone(),
                    project: project_of(&rev.content().project),
                    utc_ms: date.map_or(0, |d| d.utc_ms()),
                    offset_minutes: date.map_or(0, |d| d.offset_minutes()),
                }
            })
            .collect();
        entries.sort_by(|a, b| b.utc_ms.cmp(&a.utc_ms).then(a.id.cmp(&b.id)));
        let others = book
            .notes()
            .map(|(id, rev)| {
                let content = rev.content();
                let editor = Editor::restored(
                    id.clone(),
                    content.title.clone(),
                    project_of(&content.project),
                    content.text(),
                    rev.number(),
                );
                (id.clone(), editor)
            })
            .collect();
        let last = store.last_edited_note().ok().flatten();
        // Préférences du poste, lues avant que la base ne parte au fil de sauvegarde. Une
        // préférence illisible vaut absente.
        let pref = |key: &str| store.preference(key).ok().flatten();
        // Choix d'accélération enregistré : il l'emporte sur ZVENO_VULKAN.
        let acceleration = pref(acceleration::KEY);
        // Chemin vide : choix effacé.
        let local_choice = pref(crate::inference::model::CHOSEN_KEY)
            .filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from);
        let speech_choice = pref(crate::inference::model::SPEECH_CHOSEN_KEY)
            .filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from);
        let speech_gpu_pref = pref(recording::GPU_KEY);
        let language = Lang::from_key(&pref(settings::LANGUAGE_KEY).unwrap_or_default());
        let appearance =
            appearance::from_key(&pref(appearance::APPEARANCE_KEY).unwrap_or_default());
        let speech_lang_pref = pref(recording::SPEECH_KEY);
        let echo = pref(recording::ECHO_KEY)
            .and_then(|key| crate::capture::echo::Method::from_key(&key))
            .unwrap_or_default();
        let transcription = recording::Transcription::new(
            crate::speech::Config::discover(None, speech_choice.as_deref()),
            speech_gpu_pref.as_deref(),
            speech_lang_pref.as_deref(),
        );
        let meeting_details = pref(agenda::DETAILS_KEY).as_deref() == Some("oui");
        let live = live::Live::new(pref(live::KEY).as_deref() == Some("oui"));
        let mcp = mcp::State::new(pref(crate::mcp::KEY).as_deref() == Some("oui"));
        let consent = consent::Consent {
            message: pref(consent::MESSAGE_KEY).unwrap_or_default(),
            off: pref(consent::OFF_KEY).as_deref() == Some("non"),
            ..Default::default()
        };
        let updates = updates::Updates::new(
            pref(updates::KEY).as_deref() == Some("non"),
            pref(updates::LATER_KEY).and_then(|v| crate::updates::Version::parse(&v)),
        );
        let templates = reading::TemplatePrefs {
            default: pref(reading::DEFAULT_KEY)
                .and_then(|k| Template::from_key(&k))
                .unwrap_or_default(),
            by_meeting: store
                .preferences_with(reading::MEETING_PREFIX)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(uid, k)| Some((uid, Template::from_key(&k)?)))
                .collect(),
            stamps: pref(crate::inference::report::STAMPS_KEY).as_deref() == Some("oui"),
        };
        let mut reading = reading::Reading::default();
        reading.template = templates.default;
        let meeting_links = store.meeting_links().unwrap_or_default();
        let recovered = store.interrupted_captures();
        let reports = store.report_states(&book);
        let (mut saver, acks) = Saver::spawn(store, book, notify);
        let mut recorder = crate::capture::Recorder::default();
        recorder.echo = echo;
        saver.relay_voice(recorder.finals());
        let mut zveno = Self {
            saver: Some(saver),
            acks,
            entries,
            others,
            open: None,
            search: search::Search::default(),
            show_preview: false,
            reading_view: None,
            show_verbatim: false,
            show_home: true,
            compact: false,
            restore_sidebar: false,
            library: false,
            calendar: Default::default(),
            project_filter: None,
            devices: Default::default(),
            errors: Default::default(),
            diagnostics: Default::default(),
            created: 0,
            focus: false,
            first_save: None,
            export: None,
            capture_prompt: false,
            transcription,
            setup: recording::Setup::default(),
            verbatim: verbatim::Verbatim::default(),
            reading,
            templates,
            agenda: None,
            agenda_link: String::new(),
            capture_session: None,
            ending: None,
            starting: None,
            recovered: Default::default(),
            report: Default::default(),
            links: links::State::new(meeting_links),
            speech_setup: Default::default(),
            speech_choice,
            speech_gpu_pref,
            speech_lang_pref,
            language,
            appearance,
            repaint: None,
            agenda_status: None,
            data_dir: None,
            local_origin: None,
            local_choice,
            acceleration_pref: acceleration.clone(),
            model_setup: Default::default(),
            agenda_import: None,
            catch_up: Default::default(),
            watchdog: Default::default(),
            visio: None,
            corpus: Default::default(),
            settings_tab: Default::default(),
            command_bar: Default::default(),
            visio_app: None,
            consent,
            live,
            mcp,
            actions: Default::default(),
            dictation: Default::default(),
            meeting_details,
            local: crate::inference::LocalConfig::from_env().map(|config| {
                std::sync::Arc::new(crate::inference::LocalTransport::new(
                    model_setup::with_acceleration(config, acceleration.as_deref()),
                ))
            }),
            acceleration: Default::default(),
            speech_speed: Default::default(),
            updates,
            recorder,
            captures_refused: 0,
            closing: None,
            discard_on_close: false,
            keep_in_background: false,
            custom_window: false,
            quitting: false,
        };
        match recovered {
            Ok(rows) => zveno.recovered = rows,
            Err(e) => zveno.errors.push(e.to_string()),
        }
        match reports {
            Ok(rows) => {
                for (note, state) in rows {
                    zveno.report_received(note, Ok(state));
                }
            }
            Err(e) => zveno.errors.push(e.to_string()),
        }
        if let Some(last) = last {
            zveno.open(&last);
            zveno.focus = false;
        }
        zveno
    }

    pub fn title(&self) -> Option<&str> {
        self.open.as_ref().map(|o| o.title.as_str())
    }

    pub fn project(&self) -> Option<&str> {
        self.open.as_ref().map(|o| o.project.as_str())
    }

    /// Titre saisi à la main : il ne suit plus la première ligne.
    pub fn set_title(&mut self, title: String, now: Instant) {
        if let Some(open) = &mut self.open
            && open.title != title
        {
            open.title = title;
            open.title_auto = false;
            open.touch(now);
            self.search.invalidate();
        }
    }

    pub fn set_project(&mut self, project: String, now: Instant) {
        if let Some(open) = &mut self.open
            && open.project != project
        {
            open.project = project;
            open.touch(now);
            self.search.invalidate();
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn open_note(&self) -> Option<&NoteId> {
        self.open.as_ref().map(|o| &o.id)
    }

    pub fn text(&self) -> Option<&str> {
        self.open.as_ref().map(|o| o.draft.text())
    }

    pub fn status(&self) -> Option<SaveStatus> {
        self.open.as_ref().map(|o| o.draft.status())
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Crée une note vide, l'ouvre et place le curseur dedans.
    pub fn new_note(&mut self) {
        if !self.can_switch() {
            return;
        }
        let now = now_ms();
        self.created += 1;
        let note = NoteId::new(format!("n-{now}-{}-{}", std::process::id(), self.created))
            .expect("identifiant non vide");
        let session = SessionId::new(format!("manuel-{}", note.as_str())).expect("non vide");
        let date = clock::local_date(now);
        let command = Command::Create {
            id: CommandId::new(format!("creer/{}", note.as_str())).expect("non vide"),
            session: session.clone(),
            note: note.clone(),
            date: date.clone(),
            author: AuthorId::new(AUTHOR).expect("non vide"),
            content: content_of("", "", ""),
        };
        if let Err(err) = self.send(Request::Apply(command)) {
            self.errors.push(err);
            return;
        }
        self.entries.insert(
            0,
            Entry {
                id: note.clone(),
                session,
                title: title_of(""),
                project: String::new(),
                utc_ms: now,
                offset_minutes: date.offset_minutes(),
            },
        );
        self.search.invalidate();
        self.select(Editor::restored(
            note,
            title_of(""),
            String::new(),
            String::new(),
            RevisionNumber::FIRST,
        ));
    }

    /// Quitte l'accueil, la bibliothèque et les appareils pour la note.
    fn show_note(&mut self) {
        if self.compact {
            self.show_home = false;
        }
        self.library = false;
        self.devices.close();
        self.focus = true;
    }

    fn select(&mut self, editor: Editor) {
        self.show_note();
        self.reading = Default::default();
        self.catch_up = Default::default();
        self.reading.template = self.templates.default;
        self.verbatim.view = Default::default();
        self.stop_capture(false);
        if let Some(previous) = self.open.replace(editor) {
            self.others.insert(previous.id.clone(), previous);
        }
    }

    fn can_switch(&mut self) -> bool {
        if self.reading.saving || self.reading.editing.is_some() {
            self.show_review();
            self.reading.error = Some(
                t!(
                    "Terminez la relecture de cet ajout avant de changer de note.",
                    "Finish reviewing this item before switching notes."
                )
                .into(),
            );
            return false;
        }
        if self.verbatim.view.saving || self.verbatim.view.unfinished() {
            self.show_transcript(None);
            self.verbatim.view.error = Some(
                t!(
                    "Terminez la correction avant de changer de note.",
                    "Finish the correction before switching notes."
                )
                .into(),
            );
            return false;
        }
        self.flush();
        // Si la file est pleine, le brouillon doit rester actif pour le prochain essai.
        !self.open.as_ref().is_some_and(|o| {
            o.draft
                .pending()
                .is_some_and(|(seq, _)| o.sent != Some(seq))
        })
    }

    /// Ouvre une note existante, après avoir sauvegardé celle en cours.
    pub fn open(&mut self, id: &NoteId) {
        if self.open_note() == Some(id) {
            self.show_note();
        } else if self.can_switch()
            && let Some(editor) = self.others.remove(id)
        {
            self.select(editor);
        }
    }

    /// Remplace le texte de la note ouverte, comme le ferait l'éditeur.
    pub fn edit(&mut self, text: String, now: Instant) {
        if let Some(open) = &mut self.open
            && open.draft.text() != text
        {
            if open.title_auto {
                open.title = title_of(&text);
            }
            open.edit(text, now);
            self.search.invalidate();
        }
    }

    /// Lit les accusés et envoie le brouillon après une pause de frappe. Ne bloque jamais.
    pub fn tick(&mut self, now: Instant) {
        loop {
            match self.acks.try_recv() {
                Ok(ack) => self.on_ack(ack, now),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        self.discard_cancelled();
        self.collect_voice();
        self.end_finished_session();
        self.report_events();
        self.watch_capture(now);
        self.live_tick(now);
        self.dictation_tick(now);
        self.visio_events();
        self.updates_tick();
        self.request_timeline();
        self.request_review();
        let due = self.open.as_ref().is_some_and(|o| {
            o.last_edit
                .is_some_and(|t| now.duration_since(t) >= SAVE_DELAY)
        });
        if due {
            self.send_draft();
        }
        self.send_other_drafts();
        if let Some(saver) = &self.saver
            && self.open.as_ref().is_none_or(|o| o.last_edit.is_none())
        {
            self.search.dispatch(saver);
            if self.command_bar.open {
                self.command_bar.search.dispatch(saver);
            }
        }
    }

    /// B01 · Fenêtre masquée : eframe ne dessine plus rien mais appelle cette logique.
    /// Sauvegarde, verbatim et agenda continuent ; réveil régulier tant qu'une capture tourne.
    pub fn background(&mut self, ctx: &egui::Context) {
        self.tick(Instant::now());
        self.agenda_events(ctx);
        // Après l'arrêt, continuer tant que des passages restent à transcrire ou à écrire :
        // la fenêtre masquée ne demande plus d'images d'elle-même.
        let capturing = self.recorder.status().phase != zveno_core::capture::Phase::Idle;
        if capturing
            || self.recorder.draining()
            || self.ending.is_some()
            || self.live_pending()
            || self.dictating()
        {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    /// « Quitter » depuis l'icône : la prochaine demande de fermeture ferme vraiment.
    pub fn quit(&mut self) {
        self.quitting = true;
    }

    /// Envoie tout de suite le brouillon en attente, sans attendre la pause.
    pub fn flush(&mut self) {
        self.send_draft();
    }

    /// Prochaine échéance de sauvegarde, pour réveiller l'affichage.
    pub fn next_deadline(&self, now: Instant) -> Option<Duration> {
        let last = self.open.as_ref()?.last_edit?;
        Some((last + SAVE_DELAY).saturating_duration_since(now))
    }

    /// Sauvegarde le brouillon, arrête le thread et rend l'état durable.
    pub fn shutdown(&mut self) -> Option<(Store, Notebook)> {
        self.saver.as_ref()?;
        self.devices.shutdown();
        self.stop_capture(false);
        self.stop_dictation();
        // Continuer à sauvegarder pendant le vidage, même si les deux files
        // (demandes et accusés) étaient pleines au dernier évènement graphique.
        loop {
            while let Ok(ack) = self.acks.try_recv() {
                self.on_ack(ack, Instant::now());
            }
            self.dictation_tick(Instant::now());
            self.flush();
            self.send_other_drafts();
            self.collect_voice();
            let voice = self.verbatim.error.is_none() && self.recorder.draining();
            let unsent = self
                .open
                .iter()
                .chain(self.others.values())
                .any(|o| o.last_edit.is_some());
            if !voice && !unsent && !self.dictating() {
                break;
            }
            match self.acks.recv_timeout(Duration::from_millis(20)) {
                Ok(ack) => self.on_ack(ack, Instant::now()),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        self.recorder.shutdown();
        if self.verbatim.error.is_none() && !self.recorder.draining() {
            self.retry_ending();
            self.finish_capture(false);
        }
        let mut saver = self.saver.take()?;
        saver.finish_requests();
        while let Ok(ack) = self.acks.recv() {
            self.on_ack(ack, Instant::now());
        }
        Some(saver.close())
    }

    fn send_draft(&mut self) {
        if let Some(mut open) = self.open.take() {
            self.save_editor(&mut open);
            self.open = Some(open);
        }
    }

    /// Une phrase dictée peut arriver après le changement de note : l'autre note se sauvegarde.
    fn send_other_drafts(&mut self) {
        let waiting: Vec<_> = self
            .others
            .values()
            .filter(|e| e.last_edit.is_some())
            .map(|e| e.id.clone())
            .collect();
        for id in waiting {
            if let Some(mut editor) = self.others.remove(&id) {
                self.save_editor(&mut editor);
                self.others.insert(id, editor);
            }
        }
    }

    fn save_editor(&mut self, editor: &mut Editor) {
        let Some((seq, text)) = editor.draft.pending() else {
            editor.last_edit = None;
            return;
        };
        if editor.sent == Some(seq) {
            editor.last_edit = None;
            return;
        }
        let content = content_of(&editor.title, &editor.project, text);
        let title = content.title.clone();
        let project = project_of(&content.project);
        let request = Request::SaveDraft {
            note: editor.id.clone(),
            seq,
            author: AuthorId::new(AUTHOR).expect("non vide"),
            content,
        };
        match self.saver.as_ref().map(|s| s.send(request)) {
            Some(Ok(())) => {
                editor.sent = Some(seq);
                editor.last_edit = None;
                if let Some(entry) = self.entries.iter_mut().find(|e| e.id == editor.id) {
                    entry.title = title;
                    entry.project = project;
                }
            }
            // File pleine : on réessaie à la prochaine image, la saisie continue.
            Some(Err(SendError::Full(_))) => {}
            Some(Err(SendError::Stopped(_))) | None => {
                self.errors.push(
                    t!(
                        "Sauvegarde arrêtée : relancer l'application",
                        "Saving has stopped: restart the application"
                    )
                    .into(),
                );
                editor.last_edit = None;
            }
        }
    }

    /// Enregistre une préférence du poste (table `preferences`) ; l'échec est affiché.
    pub(super) fn save_preference(&mut self, key: &str, value: &str) {
        if let Err(e) = self.send(Request::SavePreference {
            key: key.into(),
            value: value.into(),
        }) {
            self.errors.push(e);
        }
    }

    fn send(&self, request: Request) -> Result<(), String> {
        match self.saver.as_ref().map(|s| s.send(request)) {
            Some(Ok(())) => Ok(()),
            Some(Err(SendError::Full(_))) => Err(t!(
                "File de sauvegarde pleine, réessayer",
                "Save queue full, try again"
            )
            .into()),
            _ => Err(t!("Sauvegarde arrêtée", "Saving has stopped").into()),
        }
    }

    /// Une image complète. Appelée par eframe et par les tests sans écran.
    pub fn frame(&mut self, ui: &mut egui::Ui) {
        let start = Instant::now();
        self.draw(ui);
        self.trace_frame(start);
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let now = Instant::now();
        if self.repaint.is_none() {
            self.repaint = Some(ui.ctx().clone());
        }
        self.agenda_events(ui.ctx());
        let compact = ui.available_width() < 740.;
        if compact && !self.compact {
            self.restore_sidebar = self.show_home;
            self.show_home = false;
        } else if !compact && self.compact && self.restore_sidebar {
            self.show_home = true;
        }
        self.compact = compact;
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::N)) {
            self.new_note();
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.show_home = true;
            self.focus = false;
            self.search.focus = true;
        }
        // Barre centrale : Ctrl+Espace (souvent pris par la méthode de saisie) ou Ctrl+K.
        if ui.input_mut(|i| {
            i.consume_key(egui::Modifiers::COMMAND, egui::Key::Space)
                | i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)
        }) {
            if self.command_bar.open {
                self.command_bar.open = false;
            } else {
                self.open_command_bar();
            }
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::D)) {
            self.toggle_dictation();
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Comma)) {
            self.settings();
        }
        if self.devices.visible
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.devices.close();
        }
        self.devices.poll(ui.ctx());
        self.tick(now);
        if self.custom_window {
            window::resize_edges(ui.ctx());
        }
        let p = theme::palette(ui.ctx());
        if self.show_home {
            egui::Panel::left("accueil")
                .resizable(true)
                .default_size(232.)
                .min_size(210.)
                .max_size(330.)
                .frame(
                    egui::Frame::new()
                        .fill(p.side)
                        .inner_margin(egui::Margin::symmetric(13, 16)),
                )
                .show(ui, |ui| self.sidebar(ui));
        }
        egui::Panel::top("commandes")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(p.paper)
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| self.top_bar(ui));
        // Bandeaux sous la barre du haut, du plus urgent au plus discret.
        self.alerts_banner(ui);
        self.recovery_banner(ui);
        self.report_notice(ui);
        if self.visio_app.is_some() {
            theme::banner(ui, "visio-detectee", p.accent_soft, |ui| {
                self.visio_banner(ui)
            });
        }
        if self.consent.showing {
            theme::banner(ui, "prevenir-participants", p.accent_soft, |ui| {
                self.consent_banner(ui)
            });
        }
        if self.open_note().is_some_and(|n| self.report_running_for(n)) {
            theme::banner(ui, "compte-rendu", p.accent_soft, |ui| {
                self.report_banner(ui)
            });
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(500));
        }
        // Les Réglages ont leur propre ligne.
        if !self.devices.visible {
            self.update_banner(ui);
        }
        let note = !self.browsing() && !self.devices.visible;
        let transcript = note && self.show_verbatim;
        let review = note && self.reading.visible && !transcript;
        let narrow = ui.available_width() < 640.0;
        if transcript && !narrow {
            theme::side_panel(ui, "verbatim", 340.0, |ui| self.transcript_panel(ui));
        } else if review && !narrow {
            theme::side_panel(ui, "relecture", 380.0, |ui| self.review_panel(ui));
        }
        if note && !(narrow && (review || transcript)) && ui.available_width() > 330. {
            egui::Panel::bottom("outils-note")
                .show_separator_line(false)
                .frame(egui::Frame::new().fill(p.paper).inner_margin(16.))
                .show(ui, |ui| {
                    self.dictation_error(ui);
                    let roomy = ui.available_width() > 324. + self.dictation_width();
                    ui.horizontal(|ui| {
                        let width = 324. + self.dictation_width();
                        ui.add_space(((ui.available_width() - width) * 0.5).max(0.));
                        egui::Frame::new()
                            .fill(p.surface)
                            .stroke(egui::Stroke::new(1., p.rule))
                            .corner_radius(24.)
                            .inner_margin(6.)
                            .shadow(egui::Shadow {
                                offset: [0, 3],
                                blur: 12,
                                spread: 0,
                                color: egui::Color32::from_black_alpha(14),
                            })
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 2.;
                                    self.dictation_button(ui, roomy);
                                    if ui
                                        .selectable_label(
                                            self.show_verbatim,
                                            t!("Verbatim", "Transcript"),
                                        )
                                        .clicked()
                                    {
                                        self.show_verbatim = !self.show_verbatim;
                                        self.show_preview = false;
                                    }
                                    if ui
                                        .selectable_label(
                                            self.reading.visible && !self.show_verbatim,
                                            t!("Relire les ajouts", "Review items"),
                                        )
                                        .clicked()
                                    {
                                        if review {
                                            self.reading.visible = false;
                                        } else {
                                            self.show_review();
                                        }
                                    }
                                    if ui
                                        .selectable_label(
                                            self.show_preview,
                                            t!("Aperçu", "Preview"),
                                        )
                                        .clicked()
                                    {
                                        self.show_preview = !self.show_preview;
                                        self.reading.visible = false;
                                        self.show_verbatim = false;
                                        if narrow {
                                            self.show_home = false;
                                        }
                                    }
                                });
                            });
                    });
                });
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(p.paper))
            .show(ui, |ui| {
                if transcript && narrow {
                    self.transcript_panel(ui)
                } else if review && narrow {
                    self.review_panel(ui)
                } else {
                    self.editor(ui, now)
                }
            });
        self.export_window(ui.ctx());
        self.mcp_guide(ui.ctx());
        self.action_card(ui.ctx());
        self.delete_dialog(ui.ctx());
        self.command_bar(ui.ctx());
        self.corpus_window(&ui.ctx().clone());
        self.capture_window(ui.ctx());
        self.update_window(ui.ctx());
        if ui.ctx().input(|i| i.viewport().close_requested())
            && self.keep_in_background
            && !self.quitting
            && !self.discard_on_close
        {
            self.flush();
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else if ui.ctx().input(|i| i.viewport().close_requested())
            && !self.discard_on_close
            && !self.close_requested()
        {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        self.closing_window(ui.ctx());
        self.tick(now);
        if let Some(wait) = self.next_deadline(now) {
            ui.ctx().request_repaint_after(wait);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::friendly_day;

    #[test]
    fn jours_lisibles_dans_l_historique() {
        let (today, yesterday) = ("2026-12-18", "2026-12-17");
        assert_eq!(friendly_day("2026-12-18", today, yesterday), "Aujourd'hui");
        assert_eq!(friendly_day("2026-12-17", today, yesterday), "Hier");
        assert_eq!(friendly_day("2026-03-05", today, yesterday), "5 mars 2026");
        assert_eq!(friendly_day("2026-13-05", today, yesterday), "2026-13-05");
        assert_eq!(friendly_day("inconnu", today, yesterday), "inconnu");
    }
}
