//! Écritures hors de la boucle d'interface.
//!
//! Un seul thread possède la base et le carnet confirmé. Il traite les demandes dans l'ordre,
//! ne garde que le dernier brouillon en attente pour chaque note et renvoie un accusé par demande traitée.
//!
//! Les demandes de l'interface réservent leurs accusés à l'admission. Si elle ne les lit
//! plus, elle récupère ses demandes en excès. L'écrivain reste disponible pour le verbatim.

use crate::capture::journal::Incident;
use carnet_core::t;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::JoinHandle;

use carnet_core::{
    Applied, AuthorId, Change, Command, CommandId, Content, EditSeq, NoteError, NoteId, Notebook,
    RevisionNumber, SessionId,
};

use super::{Erasure, Filter, Hit, Inventory, Store, StoreError};
use crate::inference::{RemoteConfig, Stop, TokenGauge};
use crate::system::{now_ms, now_nanos};

/// L06 · Passages envoyés au moteur pour une question sur toutes les réunions.
pub const CORPUS_LIMIT: usize = 40;

#[derive(Debug)]
pub enum Request {
    CancelJob(SessionId),
    /// S05 · Aperçu de synthèse de toute la séance. Rien ne part avant confirmation.
    PrepareSynthesis {
        session: SessionId,
        note: NoteId,
        profile: crate::inference::Simulation,
    },
    /// Confirme l'aperçu en attente de la séance, avec le moteur choisi.
    ConfirmSynthesis {
        session: SessionId,
        engine: super::Engine,
    },
    /// Réglages de la voie distante, sans la clé.
    SaveRemoteSettings(super::RemoteSettings),
    /// Range la clé au trousseau du système. Jamais écrite dans la base.
    SaveRemoteKey(crate::inference::Secret),
    /// Réglages actuels et tokens consommés ce mois-ci.
    ReadRemote,
    ReadBalance,
    /// Fin de séance : capture arrêtée et verbatim écrit. Sans effet si déjà terminée.
    EndSession {
        session: SessionId,
        ended_utc_ms: i64,
    },
    /// Nouvelle capture dans une séance terminée.
    ReopenSession(SessionId),
    FinishCapture {
        session: SessionId,
        ended_utc_ms: i64,
        incomplete: bool,
    },
    /// Préférence locale (clé, valeur).
    SavePreference {
        key: String,
        value: String,
    },
    /// L01 · Passages définitifs des dernières minutes, pour le rattrapage.
    Recent {
        session: SessionId,
        minutes: u32,
        remote: Option<RemoteConfig>,
    },
    /// L03 · Propositions au fil de la réunion, sur ce poste.
    Live {
        session: SessionId,
        stage: super::LiveStage,
        local: Arc<crate::inference::LocalTransport>,
    },
    StartReport {
        session: SessionId,
        note: NoteId,
        local: Arc<crate::inference::LocalTransport>,
    },
    InsertReport {
        note: NoteId,
        generation: String,
        expected: RevisionNumber,
        append: bool,
    },
    DiscardReport {
        note: NoteId,
        generation: String,
    },
    /// B02 · Range le lien iCal secret au trousseau. Jamais écrit dans la base.
    SaveAgendaLink(crate::inference::Secret),
    /// B02 · Retire le lien iCal du trousseau.
    DeleteAgendaLink,
    /// B06 · Relie une note à une réunion de l'agenda, ou la délie.
    LinkMeeting {
        note: NoteId,
        link: Option<crate::agenda::MeetingLink>,
    },
    RefuseSynthesis(SessionId),
    ReadReview(NoteId),
    /// E03 · Passages d'où viennent les actions de la note.
    ActionSources(NoteId),
    Decide(super::ReviewChoice),
    Timeline(SessionId),
    ChangePassage(super::ChangePassage),
    /// T05 · Lot du relais du verbatim. La réponse ne passe pas par la file d'accusés.
    Voice {
        items: Vec<crate::speech::Final>,
        /// C13 · Incidents de capture, dans la même transaction.
        notes: Vec<crate::capture::journal::Entry>,
        reply: SyncSender<super::relay::Written>,
    },
    /// L06 · Passages de toutes les réunions pour une question.
    Corpus {
        question: String,
    },
    /// Lecture ordonnée avec les écritures. L'accueil identifie la saisie par son numéro.
    Search {
        generation: u64,
        input: String,
        filter: Filter,
        limit: usize,
    },
    /// Commande complète, par exemple une création ou une acceptation explicite.
    Apply(Command),
    /// Dernier état d'un brouillon. La révision parente est la révision courante au moment d'écrire.
    SaveDraft {
        note: NoteId,
        seq: EditSeq,
        author: AuthorId,
        content: Content,
    },
    /// Aperçu (`dir` absent) ou écriture de l'export de la révision courante, hors affichage.
    Export {
        note: NoteId,
        choice: carnet_core::export::Choice,
        dir: Option<std::path::PathBuf>,
    },
    /// Effacement transactionnel. Pour une séance, le carnet confirmé l'oublie aussi.
    Erase {
        session: SessionId,
        mode: Erasure,
        now_utc_ms: i64,
    },
}

#[derive(Debug)]
pub enum Ack {
    /// Fin ou réouverture de séance enregistrée.
    CaptureMarked {
        session: SessionId,
        /// Position de la séance où reprendre, en ms.
        result: Result<u64, String>,
    },
    SessionMarked {
        result: Result<(), String>,
    },
    /// Fin de capture confirmée par la base, ou refusée.
    CaptureFinished {
        session: SessionId,
        result: Result<(), String>,
    },
    Balance(Result<super::TokenBalance, String>),
    Remote {
        result: Result<(Option<super::RemoteSettings>, u64), String>,
    },
    KeySaved {
        result: Result<(), String>,
    },
    AgendaLinkSaved {
        result: Result<(), String>,
    },
    AgendaLinkDeleted {
        result: Result<(), String>,
    },
    MeetingLinked {
        result: Result<(), String>,
    },
    PreferenceSaved {
        key: String,
        result: Result<(), String>,
    },
    Recent {
        session: SessionId,
        minutes: u32,
        stop: Stop,
        remote: Option<(RemoteConfig, Arc<TokenGauge>)>,
        result: Result<Vec<(u64, String)>, String>,
    },
    Report {
        note: NoteId,
        result: Result<super::ReportState, super::ReportError>,
    },
    InsertedReport {
        note: NoteId,
        result: Result<super::InsertedReport, super::ReportError>,
    },
    SynthesisPreview {
        session: SessionId,
        result: Result<super::SynthesisPreview, String>,
    },
    Live {
        session: SessionId,
        stage: super::LiveStage,
        result: Result<super::LiveState, String>,
    },
    JobChanged {
        session: SessionId,
        result: Result<(), String>,
    },
    ActionSources {
        note: NoteId,
        result: Result<Vec<super::ActionSource>, String>,
    },
    Review {
        note: NoteId,
        result: Result<Box<super::ReviewPage>, String>,
    },
    Decided {
        note: NoteId,
        result: Result<(), String>,
    },
    Timeline {
        session: SessionId,
        result: Result<(Vec<super::Passage>, Vec<Incident>), String>,
    },
    PassageChanged {
        session: SessionId,
        result: Result<(), String>,
    },
    Search {
        generation: u64,
        result: Result<Vec<Hit>, String>,
    },
    Corpus {
        question: String,
        stop: Stop,
        result: Result<Vec<super::CorpusPassage>, String>,
    },
    Command {
        id: CommandId,
        result: Result<Applied, String>,
    },
    Draft {
        note: NoteId,
        seq: EditSeq,
        result: Result<RevisionNumber, String>,
    },
    Export {
        note: NoteId,
        /// Révision exportée, à montrer avec l'aperçu.
        revision: Option<RevisionNumber>,
        text: Result<String, String>,
        /// Absent pour un aperçu.
        written: Option<Result<crate::export::Written, String>>,
    },
    Erased {
        session: SessionId,
        mode: Erasure,
        result: Result<Inventory, String>,
    },
}

/// Capacité par défaut de la file de demandes.
pub const QUEUE_CAPACITY: usize = 64;

/// Demande non acceptée, rendue à l'appelant.
#[derive(Debug)]
pub enum SendError {
    /// File pleine : réessayer plus tard, par exemple à la prochaine image.
    Full(Box<Request>),
    /// Thread arrêté : la sauvegarde n'est plus possible dans ce lancement.
    Stopped(Box<Request>),
}

impl Request {
    fn name(&self) -> &'static str {
        match self {
            Self::PrepareSynthesis { .. } => "preparer_synthese",
            Self::ConfirmSynthesis { .. } => "confirmer_synthese",
            Self::SaveRemoteSettings(_) => "regler_fournisseur",
            Self::SaveRemoteKey(_) => "ranger_cle",
            Self::ReadRemote => "lire_fournisseur",
            Self::ReadBalance => "lire_consommation",
            Self::EndSession { .. } => "terminer_seance",
            Self::ReopenSession(_) => "rouvrir_seance",
            Self::FinishCapture { .. } => "finir_capture",
            Self::SavePreference { .. } => "preference",
            Self::Recent { .. } => "passages_recents",
            Self::Live { .. } => "propositions_direct",
            Self::StartReport { .. } => "lancer_compte_rendu",
            Self::InsertReport { .. } => "inserer_compte_rendu",
            Self::DiscardReport { .. } => "ecarter_compte_rendu",
            Self::SaveAgendaLink(_) => "ranger_lien_agenda",
            Self::DeleteAgendaLink => "retirer_lien_agenda",
            Self::LinkMeeting { .. } => "relier_reunion",
            Self::RefuseSynthesis(_) => "refuser_synthese",
            Self::CancelJob(_) => "annuler_travail",
            Self::ReadReview(_) => "lire_relecture",
            Self::ActionSources(_) => "sources_actions",
            Self::Decide(_) => "decider",
            Self::Timeline(_) => "lire_chronologie",
            Self::ChangePassage(_) => "corriger_passage",
            Self::Voice { .. } => "verbatim",
            Self::Corpus { .. } => "passages_toutes_reunions",
            Self::Search { .. } => "recherche",
            Self::Apply(_) => "commande",
            Self::SaveDraft { .. } => "brouillon",
            Self::Export { .. } => "export",
            Self::Erase { .. } => "effacement",
        }
    }

    fn replies(&self) -> usize {
        match self {
            Self::Voice { .. } => 0, // Le relais a son propre canal.
            // Démarrage puis fin du travail.
            Self::ConfirmSynthesis { .. } | Self::StartReport { .. } | Self::Live { .. } => 2,
            _ => 1,
        }
    }
}

/// Une place est soit libre, soit réservée (demande, travail en cours), soit occupée
/// par un accusé non lu. Les données elles-mêmes transitent par les canaux.
#[derive(Clone)]
struct Slots(Arc<AtomicUsize>);

impl Slots {
    fn reserve(&self, count: usize) -> bool {
        self.0
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |free| {
                free.checked_sub(count)
            })
            .is_ok()
    }

    fn release(&self, count: usize) {
        self.0.fetch_add(count, Ordering::Relaxed);
    }
}

/// La lecture d'un accusé rend sa place à la prochaine demande de l'interface.
pub struct Acks {
    inbox: Receiver<Ack>,
    slots: Slots,
}

impl Acks {
    pub fn try_recv(&self) -> Result<Ack, mpsc::TryRecvError> {
        self.inbox.try_recv().inspect(|_| self.slots.release(1))
    }

    pub fn recv(&self) -> Result<Ack, mpsc::RecvError> {
        self.inbox.recv().inspect(|_| self.slots.release(1))
    }

    pub fn recv_timeout(
        &self,
        timeout: std::time::Duration,
    ) -> Result<Ack, mpsc::RecvTimeoutError> {
        self.inbox
            .recv_timeout(timeout)
            .inspect(|_| self.slots.release(1))
    }
}

struct Replies {
    sender: SyncSender<Ack>,
    slots: Slots,
    wake: SyncSender<()>,
}

impl Replies {
    fn publish(&self, ack: Ack) {
        match self.sender.try_send(ack) {
            Ok(()) => {
                let _ = self.wake.try_send(());
            }
            Err(TrySendError::Disconnected(_)) => self.slots.release(1),
            Err(TrySendError::Full(_)) => unreachable!("chaque accusé a une place réservée"),
        }
    }
}

pub struct Saver {
    /// Arrêté avant le thread de sauvegarde, dont il garde un émetteur.
    relay: Option<super::relay::Relay>,
    requests: Option<SyncSender<Request>>,
    slots: Slots,
    thread: Option<JoinHandle<(Store, Notebook)>>,
    wake: Option<SyncSender<()>>,
    notifier: Option<JoinHandle<()>>,
}

impl Saver {
    /// `notify` invite l'interface à relire les accusés et le bilan du verbatim.
    /// Plusieurs changements peuvent déclencher un seul réveil.
    pub fn spawn(
        store: Store,
        notebook: Notebook,
        notify: impl Fn() + Send + 'static,
    ) -> (Saver, Acks) {
        Self::with_capacity(store, notebook, QUEUE_CAPACITY, notify)
    }

    /// La fermeture termine les demandes acceptées, même si les accusés restent à lire.
    pub fn with_capacity(
        store: Store,
        notebook: Notebook,
        capacity: usize,
        notify: impl Fn() + Send + 'static,
    ) -> (Saver, Acks) {
        let capacity = capacity.max(1);
        let (requests, inbox) = mpsc::sync_channel(capacity);
        // Deux places par demande au maximum, plus les travaux lancés avant l'écrivain.
        let free = 2 * capacity;
        let slots = Slots(Arc::new(AtomicUsize::new(free)));
        let (sender, outbox) = mpsc::sync_channel(free + store.jobs.len() + store.reports.len());
        // request_repaint peut attendre le verrou d'egui. Ni le relais ni l'écrivain
        // ne doivent le prendre. Un seul réveil en attente suffit pour les deux.
        let (wake, signals) = mpsc::sync_channel(1);
        let notifier = std::thread::Builder::new()
            .name("carnet-reveil".into())
            .spawn(move || {
                for () in signals {
                    notify();
                }
            })
            .expect("thread de réveil");
        let acks = Replies {
            sender,
            slots: slots.clone(),
            wake: wake.clone(),
        };
        let launch = launch_id();
        let thread = std::thread::Builder::new()
            .name("carnet-sauvegarde".into())
            .spawn(move || run(store, notebook, &launch, inbox, acks))
            .expect("thread de sauvegarde");
        (
            Saver {
                relay: None,
                requests: Some(requests),
                slots: slots.clone(),
                thread: Some(thread),
                wake: Some(wake),
                notifier: Some(notifier),
            },
            Acks {
                inbox: outbox,
                slots,
            },
        )
    }

    /// Ne bloque jamais. Rend la demande si la file est pleine ou le thread arrêté.
    pub fn send(&self, request: Request) -> Result<(), SendError> {
        let Some(sender) = &self.requests else {
            return Err(SendError::Stopped(Box::new(request)));
        };
        let replies = request.replies();
        if !self.slots.reserve(replies) {
            return Err(SendError::Full(Box::new(request)));
        }
        sender.try_send(request).map_err(|err| {
            self.slots.release(replies);
            match err {
                TrySendError::Full(request) => SendError::Full(Box::new(request)),
                TrySendError::Disconnected(request) => SendError::Stopped(Box::new(request)),
            }
        })
    }

    /// Écrit les segments transcrits de `finals` sans passer par l'affichage.
    pub(crate) fn relay_voice(&mut self, finals: Arc<crate::capture::finals::Finals>) {
        if let (Some(requests), Some(wake)) = (&self.requests, self.wake.clone()) {
            self.relay = Some(super::relay::Relay::spawn(
                finals,
                requests.clone(),
                move || {
                    let _ = wake.try_send(());
                },
            ));
        }
    }

    /// Segments écrits depuis la dernière lecture, et erreur en cours. Ne bloque pas.
    pub(crate) fn voice_report(&self) -> super::relay::Report {
        self.relay
            .as_ref()
            .map(super::relay::Relay::report)
            .unwrap_or_default()
    }

    /// Reprend l'écriture du verbatim après une erreur.
    pub(crate) fn retry_voice(&self) {
        if let Some(relay) = &self.relay {
            relay.retry();
        }
    }

    /// Le propriétaire peut continuer à lire les accusés jusqu’à déconnexion
    /// pendant que le thread termine les demandes déjà admises.
    pub(crate) fn finish_requests(&mut self) {
        // Le relais rend son émetteur une fois le lot en cours terminé.
        if let Some(relay) = &self.relay {
            relay.stop();
        }
        self.requests.take();
    }

    /// Traite les demandes déjà envoyées puis rend la base et le carnet confirmé.
    pub fn close(mut self) -> (Store, Notebook) {
        self.relay.take();
        self.requests.take();
        self.thread
            .take()
            .expect("thread présent")
            .join()
            .expect("thread de sauvegarde interrompu")
    }
}

impl Drop for Saver {
    fn drop(&mut self) {
        self.relay.take();
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.wake.take();
        if let Some(notifier) = self.notifier.take() {
            let _ = notifier.join();
        }
    }
}

fn run(
    mut store: Store,
    mut notebook: Notebook,
    launch: &str,
    inbox: Receiver<Request>,
    acks: Replies,
) -> (Store, Notebook) {
    loop {
        // Ne pas réveiller un carnet sans travail en cours. Les retours sont
        // appliqués sur ce même écrivain, même si le panneau a été replié.
        store.account();
        for (note, result) in store.finish_reports(&notebook) {
            match &result {
                Ok(_) => crate::log::info("compte_rendu.fin", &[]),
                Err(e) => crate::log::error("compte_rendu.echec", &[("cause", e.code().into())]),
            }
            acks.publish(Ack::Report { note, result });
        }
        let first = if store.jobs.is_empty() && store.reports.is_empty() && !store.ledger.active() {
            let Ok(first) = inbox.recv() else { break };
            first
        } else {
            for session in store.jobs.keys().cloned().collect::<Vec<_>>() {
                let result = store.poll_job(&notebook, &session);
                if matches!(result, Ok(false)) {
                    if !store.jobs.contains_key(&session) {
                        // Le résultat est périmé, aucune notification ne suivra.
                        acks.slots.release(1);
                    }
                } else {
                    acks.publish(Ack::JobChanged {
                        session,
                        result: result.map(|_| ()).map_err(|e| e.to_string()),
                    });
                }
            }
            match inbox.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(first) => first,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        };
        let mut batch = vec![first];
        batch.extend(inbox.try_iter());
        let accepted = batch.len();
        let batch = coalesce(batch);
        // Chaque brouillon remplacé libère sa confirmation.
        acks.slots.release(accepted - batch.len());
        for request in batch {
            let request = match request {
                Request::Voice {
                    items,
                    notes,
                    reply,
                } => {
                    let _ = reply.send(store.record_voice(items, &notes));
                    continue;
                }
                request => request,
            };
            // Une synthèse refusée, annulée ou purgée ne produira pas d'accusé de fin.
            let reserved_jobs = store.jobs.len() + store.reports.len() + (request.replies() - 1);
            let name = request.name();
            let start = std::time::Instant::now();
            let ack = handle(&mut store, &mut notebook, launch, request);
            trace(name, start.elapsed(), &ack);
            acks.slots
                .release(reserved_jobs - store.jobs.len() - store.reports.len());
            acks.publish(ack);
        }
    }
    store.tasks.close();
    for (note, result) in store.finish_reports(&notebook) {
        acks.publish(Ack::Report { note, result });
    }
    store.stop_reports();
    (store, notebook)
}

/// Entrée du trousseau qui garde la clé du fournisseur.
pub const KEY_ACCOUNT: &str = "fournisseur";

/// Une demande traitée : nom, durée et issue. Le message d'erreur reste à l'écran.
fn trace(name: &'static str, took: std::time::Duration, ack: &Ack) {
    let fields = [("demande", name.into()), ("duree", took.into())];
    if ack.failed() {
        crate::log::warn("base.refus", &fields);
    } else if took >= std::time::Duration::from_millis(500) {
        crate::log::warn("base.lente", &fields);
    } else {
        crate::log::debug("base.demande", &fields);
    }
}

impl Ack {
    fn failed(&self) -> bool {
        match self {
            Self::CaptureMarked { result, .. } => result.is_err(),
            Self::SessionMarked { result }
            | Self::CaptureFinished { result, .. }
            | Self::KeySaved { result }
            | Self::AgendaLinkSaved { result }
            | Self::AgendaLinkDeleted { result }
            | Self::MeetingLinked { result }
            | Self::PreferenceSaved { result, .. }
            | Self::JobChanged { result, .. }
            | Self::Decided { result, .. }
            | Self::PassageChanged { result, .. } => result.is_err(),
            Self::Balance(result) => result.is_err(),
            Self::Remote { result } => result.is_err(),
            Self::Live { result, .. } => result.is_err(),
            Self::Recent { result, .. } => result.is_err(),
            Self::Report { result, .. } => result.is_err(),
            Self::InsertedReport { result, .. } => result.is_err(),
            Self::SynthesisPreview { result, .. } => result.is_err(),
            Self::Review { result, .. } => result.is_err(),
            Self::ActionSources { result, .. } => result.is_err(),
            Self::Timeline { result, .. } => result.is_err(),
            Self::Search { result, .. } => result.is_err(),
            Self::Corpus { result, .. } => result.is_err(),
            Self::Command { result, .. } => result.is_err(),
            Self::Draft { result, .. } => result.is_err(),
            Self::Export { text, written, .. } => text.is_err() || matches!(written, Some(Err(_))),
            Self::Erased { result, .. } => result.is_err(),
        }
    }
}

fn read_remote(store: &Store) -> Ack {
    Ack::Remote {
        result: store
            .remote_settings()
            .and_then(|s| Ok((s, store.tokens_this_month()?)))
            .map_err(|e| e.to_string()),
    }
}

/// Un brouillon suivi d'un brouillon plus récent de la même note n'est pas écrit.
fn coalesce(batch: Vec<Request>) -> Vec<Request> {
    let mut kept: Vec<Request> = Vec::with_capacity(batch.len());
    for request in batch {
        if let (Request::SaveDraft { note, .. }, Some(Request::SaveDraft { note: previous, .. })) =
            (&request, kept.last())
            && note == previous
        {
            kept.pop();
        }
        kept.push(request);
    }
    kept
}

fn handle(store: &mut Store, notebook: &mut Notebook, launch: &str, request: Request) -> Ack {
    match request {
        Request::PrepareSynthesis {
            session,
            note,
            profile,
        } => Ack::SynthesisPreview {
            result: store.prepare_synthesis(notebook, &session, &note, profile),
            session,
        },
        Request::Live {
            session,
            stage,
            local,
        } => Ack::Live {
            result: store
                .live_step(notebook, &session, stage, &local.profile(), local)
                .map_err(|e| e.to_string()),
            stage,
            session,
        },
        Request::ConfirmSynthesis { session, engine } => Ack::JobChanged {
            result: store.confirm_synthesis(&session, engine),
            session,
        },
        Request::SaveRemoteSettings(settings) => {
            let result = store
                .save_remote_settings(&settings, now_ms() as u64)
                .map_err(|e| e.to_string());
            match result {
                Ok(()) => read_remote(store),
                Err(e) => Ack::Remote { result: Err(e) },
            }
        }
        Request::SaveRemoteKey(secret) => Ack::KeySaved {
            result: crate::inference::KeyringSecrets::app(KEY_ACCOUNT)
                .and_then(|k| k.save(&secret))
                .map_err(|_| {
                    t!(
                        "Trousseau indisponible ou verrouillé · clé non enregistrée.",
                        "Keyring unavailable or locked · key not saved."
                    )
                    .into()
                }),
        },
        Request::ReadRemote => read_remote(store),
        Request::ActionSources(note) => Ack::ActionSources {
            result: store.action_sources(&note).map_err(|e| e.to_string()),
            note,
        },
        Request::ReadBalance => Ack::Balance(store.token_balance().map_err(|e| e.to_string())),
        Request::EndSession {
            session,
            ended_utc_ms,
        } => Ack::SessionMarked {
            result: store
                .end_session(&session, ended_utc_ms)
                .map_err(|e| e.to_string()),
        },
        Request::ReopenSession(session) => Ack::CaptureMarked {
            result: store
                .resume_session(&session, now_ms())
                .map_err(|e| e.to_string()),
            session,
        },
        Request::FinishCapture {
            session,
            ended_utc_ms,
            incomplete,
        } => Ack::CaptureFinished {
            result: store
                .finish_capture(&session, ended_utc_ms, incomplete)
                .map_err(|e| e.to_string()),
            session,
        },
        Request::SavePreference { key, value } => Ack::PreferenceSaved {
            result: store
                .set_preference(&key, &value)
                .map_err(|e| e.to_string()),
            key,
        },
        Request::Recent {
            session,
            minutes,
            remote,
        } => {
            let stop = store
                .tasks
                .read(vec![session.as_str().into()], remote.is_some());
            let mut authorized = None;
            let result = (|| {
                if let Some(config) = remote {
                    let settings = store
                        .remote_settings()?
                        .filter(|s| s.consent && s.config == config)
                        .ok_or(StoreError::Erased)?;
                    let mut gauge = TokenGauge::metered(
                        settings
                            .monthly_tokens
                            .saturating_sub(store.tokens_this_month()?),
                        store.ledger.meter.clone(),
                    );
                    gauge.stop = stop.clone();
                    authorized = Some((config, Arc::new(gauge)));
                }
                store.recent_passages(&session, minutes)
            })()
            .map_err(|e: StoreError| e.to_string());
            Ack::Recent {
                result,
                session,
                minutes,
                stop,
                remote: authorized,
            }
        }
        Request::StartReport {
            session,
            note,
            local,
        } => Ack::Report {
            result: store.start_report(notebook, &session, &note, local),
            note,
        },
        Request::InsertReport {
            note,
            generation,
            expected,
            append,
        } => Ack::InsertedReport {
            result: store.insert_report(notebook, &note, &generation, expected, append),
            note,
        },
        Request::DiscardReport { note, generation } => Ack::Report {
            result: store
                .conn
                .execute(
                    "DELETE FROM report_jobs WHERE note=?1 AND generation=?2 AND state='ready'",
                    rusqlite::params![note.as_str(), generation],
                )
                .map(|_| super::ReportState::Removed)
                .map_err(|e| super::StoreError::from(e).into()),
            note,
        },
        Request::SaveAgendaLink(secret) => Ack::AgendaLinkSaved {
            result: crate::inference::KeyringSecrets::app(crate::agenda::LINK_ACCOUNT)
                .and_then(|k| k.save(&secret))
                .map_err(|_| {
                    t!(
                        "Trousseau indisponible ou verrouillé · lien non enregistré.",
                        "Keyring unavailable or locked · link not saved."
                    )
                    .into()
                }),
        },
        Request::LinkMeeting { note, link } => Ack::MeetingLinked {
            result: store
                .link_meeting(&note, link.as_ref())
                .map_err(|e| e.to_string()),
        },
        Request::DeleteAgendaLink => Ack::AgendaLinkDeleted {
            result: crate::inference::KeyringSecrets::app(crate::agenda::LINK_ACCOUNT)
                .and_then(|k| k.delete())
                .map_err(|_| {
                    t!(
                        "Trousseau indisponible ou verrouillé · lien non supprimé.",
                        "Keyring unavailable or locked · link not removed."
                    )
                    .into()
                }),
        },
        Request::RefuseSynthesis(session) => {
            store.refuse_synthesis(&session);
            Ack::JobChanged {
                session,
                result: Ok(()),
            }
        }
        Request::CancelJob(session) => Ack::JobChanged {
            result: store
                .cancel_job(&session)
                .map(|_| ())
                .map_err(|e| e.to_string()),
            session,
        },
        Request::ReadReview(note) => Ack::Review {
            result: store
                .review_page(notebook, &note)
                .map(Box::new)
                .map_err(|e| e.to_string()),
            note,
        },
        Request::Decide(choice) => Ack::Decided {
            result: store.decide(notebook, &choice).map_err(|e| e.to_string()),
            note: choice.note,
        },
        Request::Timeline(session) => Ack::Timeline {
            result: store
                .timeline(&session)
                .and_then(|rows| Ok((rows, store.incidents(&session)?)))
                .map_err(|e| e.to_string()),
            session,
        },
        Request::ChangePassage(change) => Ack::PassageChanged {
            result: store.change_passage(&change).map_err(|e| e.to_string()),
            session: change.session,
        },
        Request::Voice { .. } => unreachable!("traité par `run`, hors des accusés"),
        Request::Corpus { question } => {
            let result = store
                .corpus_passages(&question, CORPUS_LIMIT)
                .map_err(|e| e.to_string());
            let sessions = result.iter().flatten().map(|p| p.session.clone()).collect();
            Ack::Corpus {
                stop: store.tasks.read(sessions, false),
                question,
                result,
            }
        }
        Request::Search {
            generation,
            input,
            filter,
            limit,
        } => Ack::Search {
            generation,
            result: store
                .search(&input, &filter, limit)
                .map_err(|err| err.to_string()),
        },
        Request::Apply(command) => {
            let id = command_id(&command).clone();
            Ack::Command {
                id,
                result: commit(store, notebook, command).map_err(|err| err.to_string()),
            }
        }
        Request::SaveDraft {
            note,
            seq,
            author,
            content,
        } => {
            let result = draft_command(notebook, launch, &note, seq, author, content)
                .map_err(SaveError::Rule)
                .and_then(|command| commit(store, notebook, command))
                .map(|applied| applied.revision)
                .map_err(|err| err.to_string());
            Ack::Draft { note, seq, result }
        }
        Request::Export { note, choice, dir } => {
            let prepared = notebook
                .current(&note)
                .map_err(|err| format!("{err:?}"))
                .and_then(|revision| {
                    let date = notebook.date(&note).map_err(|e| format!("{e:?}"))?;
                    let proposals = store
                        .review_page(notebook, &note)
                        .map_err(|e| e.to_string())?
                        .accepted();
                    let text = if choice.follow_up {
                        carnet_core::export::follow_up(revision, date, &proposals)
                    } else {
                        carnet_core::export::document(revision, date, &proposals, choice)
                    };
                    Ok((revision.number(), revision.content().title.clone(), text))
                });
            match prepared {
                Ok((revision, title, text)) => {
                    let written = dir.map(|dir| {
                        crate::export::write(&dir, &title, &text).map_err(|e| e.to_string())
                    });
                    Ack::Export {
                        note,
                        revision: Some(revision),
                        text: Ok(text),
                        written,
                    }
                }
                Err(err) => Ack::Export {
                    note,
                    revision: None,
                    text: Err(err),
                    written: None,
                },
            }
        }
        Request::Erase {
            session,
            mode,
            now_utc_ms,
        } => {
            let result = store
                .erase(&session, mode, now_utc_ms)
                .inspect(|_| {
                    if mode == Erasure::Session {
                        notebook.erase_session(&session);
                    }
                })
                .map_err(|err| err.to_string());
            Ack::Erased {
                session,
                mode,
                result,
            }
        }
    }
}

fn draft_command(
    notebook: &Notebook,
    launch: &str,
    note: &NoteId,
    seq: EditSeq,
    author: AuthorId,
    content: Content,
) -> Result<Command, NoteError> {
    Ok(Command::Edit {
        // Unique par lancement : un numéro local repart à 1 après redémarrage.
        id: CommandId::new(format!("{}/{launch}/{}", note.as_str(), seq.get()))?,
        session: notebook.session(note)?.clone(),
        note: note.clone(),
        parent: notebook.current(note)?.number(),
        author,
        content,
    })
}

enum SaveError {
    Rule(NoteError),
    Store(StoreError),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Rule(err) => write!(f, "refusé : {err:?}"),
            SaveError::Store(err) => write!(f, "{err}"),
        }
    }
}

/// Le carnet n'avance qu'après une transaction validée.
fn commit(
    store: &mut Store,
    notebook: &mut Notebook,
    command: Command,
) -> Result<Applied, SaveError> {
    match notebook.prepare(command).map_err(SaveError::Rule)? {
        Change::Replay(applied) => Ok(applied),
        Change::New(pending) => {
            store.write(&pending).map_err(SaveError::Store)?;
            notebook.confirm(pending).map_err(SaveError::Rule)
        }
    }
}

fn command_id(command: &Command) -> &CommandId {
    match command {
        Command::Create { id, .. } | Command::Edit { id, .. } => id,
    }
}

fn launch_id() -> String {
    format!("{:x}-{:x}", now_nanos(), std::process::id())
}
