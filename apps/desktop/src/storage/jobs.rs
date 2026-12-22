//! Tentative unique après confirmation. L'intention est durable avant le départ.
//! Ni requête, ni réponse brute, ni clé dans SQLite. Aucun travail à relancer au démarrage.
use super::{Store, StoreError};
use crate::inference::{
    GenerationError, LOCAL_DESTINATION, LocalTransport, Preview, RemoteConfig, Simulation,
    TokenGauge, Transport, TransportError, generate,
};
use carnet_core::{
    NoteId, Notebook, Resolver, SegmentId, SessionId, SourceRef, Visibility,
    synthesis::{RawItem, Selection, validate},
};
use carnet_core::{t, tf};
use rusqlite::{OptionalExtension, params};
use std::sync::Arc;
use std::thread::JoinHandle;

fn uncertain() -> &'static str {
    t!(
        "Envoi possiblement effectué · coût incertain. Vérifiez la facturation. Une nouvelle tentative exige un nouvel aperçu et une confirmation.",
        "This may have been sent · uncertain cost. Check your billing. Trying again requires a new preview and a confirmation."
    )
}
fn local_interrupted() -> &'static str {
    t!(
        "Synthèse locale interrompue · rien n’a quitté le poste. Relancez un aperçu pour réessayer.",
        "Local summary interrupted · nothing left this computer. Prepare a new preview to try again."
    )
}
fn cancelled() -> &'static str {
    t!(
        "Tentative annulée · réponse écartée. Si l’envoi avait commencé, son coût reste incertain.",
        "Attempt cancelled · response discarded. If sending had started, its cost remains uncertain."
    )
}

/// Aperçu en attente de décision, gardé par l'écrivain : il ne quitte jamais ce thread.
pub(super) struct Pending {
    preview: Preview,
    selection: Selection,
    profile: Simulation,
}

/// Ce que l'interface montre avant confirmation : le texte exact et son destinataire.
#[derive(Debug)]
pub struct SynthesisPreview {
    pub text: String,
    pub destination: String,
    pub model: String,
    pub sources: usize,
    pub estimated_micro_euros: u128,
    pub estimated_tokens: u64,
}

/// Réglages de la voie distante tels que l'utilisateur les a saisis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteSettings {
    pub config: RemoteConfig,
    pub monthly_tokens: u64,
    /// Case « Je suis conscient que mes données seront partagées… » cochée.
    pub consent: bool,
}

/// Moteur choisi à la confirmation.
pub enum Engine {
    Local(Arc<LocalTransport>),
    /// Fabrique du transport distant : l'écrivain lui donne la jauge du mois.
    Remote(
        Box<dyn FnOnce(RemoteConfig, Arc<TokenGauge>) -> Arc<dyn Transport + Send + Sync> + Send>,
    ),
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Engine::Local(t) => f.debug_tuple("Local").field(t).finish(),
            Engine::Remote(_) => f.write_str("Remote"),
        }
    }
}

pub(super) struct Job {
    /// Jauge liée au registre commun de l’écrivain.
    gauge: Option<Arc<TokenGauge>>,
    progress: crate::inference::Progress,

    token: String,
    selection: Selection,
    worker: JoinHandle<Result<Vec<RawItem>, GenerationError>>,
}

fn failure(error: GenerationError) -> String {
    use GenerationError::Transport;
    match error {
        Transport(TransportError::Status(401)) => t!(
            "Clé refusée (401). Remplacez-la dans le trousseau puis confirmez un nouvel aperçu.",
            "Key rejected (401). Replace it in the keyring, then confirm a new preview."
        )
        .into(),
        Transport(TransportError::RateLimited {
            retry_after_s: Some(seconds),
        }) => tf!(
            "Quota atteint (429). Délai demandé à la réception · {seconds} s. Aucune relance automatique.",
            "Rate limit reached (429). Requested wait when received · {seconds} s. No automatic retry."
        ),
        Transport(TransportError::RateLimited {
            retry_after_s: None,
        }) => t!(
            "Quota atteint (429). Délai inconnu, aucune relance automatique.",
            "Rate limit reached (429). Unknown wait, no automatic retry."
        )
        .into(),
        Transport(TransportError::Offline) => t!(
            "Connexion indisponible · rien envoyé.",
            "No connection · nothing was sent."
        )
        .into(),
        Transport(TransportError::Interrupted) => uncertain().into(),
        Transport(TransportError::SecretUnavailable(_)) => t!(
            "Clé indisponible · rien envoyé.",
            "Key unavailable · nothing was sent."
        )
        .into(),
        Transport(TransportError::BudgetExceeded { .. }) => t!(
            "Plafond atteint · rien envoyé.",
            "Cap reached · nothing was sent."
        )
        .into(),
        Transport(TransportError::DestinationNotAllowed) => t!(
            "Destination refusée · rien envoyé.",
            "Destination refused · nothing was sent."
        )
        .into(),
        Transport(TransportError::Redirected) => t!(
            "Redirection refusée · aucun changement de destinataire.",
            "Redirect refused · the recipient was not changed."
        )
        .into(),
        Transport(TransportError::Status(code)) => tf!(
            "Échec HTTP {code} · aucun renvoi.",
            "HTTP failure {code} · not sent again."
        ),
        Transport(TransportError::TokenLimit {
            requested,
            available,
        }) => tf!(
            "Limite du mois insuffisante · environ {requested} tokens nécessaires, {available} restants. Aucun envoi supplémentaire. La limite se règle dans Réglages → Assistant IA.",
            "Monthly limit too low · about {requested} tokens needed, {available} left. Nothing more was sent. Change the limit in Settings → AI assistant."
        ),
        Transport(TransportError::Context) => t!(
            "Sélection trop grande pour le contexte du moteur.",
            "Selection too large for the engine's context."
        )
        .into(),
        Transport(TransportError::InvalidResponse) => t!(
            "Synthèse refusée. Réponse ou références invalides.",
            "Summary rejected. Invalid response or references."
        )
        .into(),
        Transport(TransportError::Engine) => t!(
            "Moteur local indisponible · rien n’a quitté le poste.",
            "Local engine unavailable · nothing left this computer."
        )
        .into(),
        GenerationError::SelectionUnavailable => t!(
            "Rien à synthétiser : aucun passage définitif ni note partageable.",
            "Nothing to summarize: no final passage or shareable note."
        )
        .into(),
        GenerationError::AlreadyRunning => t!(
            "Une synthèse est déjà en cours pour cette séance.",
            "A summary is already running for this session."
        )
        .into(),
        GenerationError::Storage => t!(
            "Base locale indisponible · rien envoyé.",
            "Local database unavailable · nothing was sent."
        )
        .into(),
        _ => t!(
            "Réponse non exploitable. Aucune proposition ajoutée.",
            "Unusable response. No suggestion was added."
        )
        .into(),
    }
}

impl Store {
    /// S05 · Toute la séance pour la synthèse locale : blocs partageables non vides de la
    /// note (révision courante), puis dernière révision de chaque passage définitif, dans
    /// l'ordre du temps. Les libellés se trient dans cet ordre. Aucune note privée.
    pub fn session_selection(
        &self,
        book: &Notebook,
        session: &SessionId,
        note: &NoteId,
    ) -> Result<Selection, StoreError> {
        let mut selection = Selection::new(session.clone(), false);
        let revision = book
            .current(note)
            .map_err(|err| StoreError::Corrupt(format!("{err:?}")))?;
        let shareable = revision
            .content()
            .blocks
            .iter()
            .filter(|b| b.visibility == Visibility::Shareable && !b.text.trim().is_empty());
        for (i, block) in shareable.enumerate() {
            let source = SourceRef::Block {
                note: note.clone(),
                block: block.id.clone(),
                revision: revision.number(),
            };
            selection
                .add(format!("N{:04}", i + 1), source)
                .map_err(|err| StoreError::Corrupt(format!("{err:?}")))?;
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, MAX(revision), MIN(start_ms) FROM segments
             WHERE session = ?1 AND stability = 'final' GROUP BY id ORDER BY 3, 1",
        )?;
        let rows = stmt.query_map([session.as_str()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for (i, row) in rows.enumerate() {
            let (id, revision) = row?;
            let source = SourceRef::Segment {
                segment: super::parse(SegmentId::new, id)?,
                revision: super::derived::revision_number(revision)?,
            };
            selection
                .add(format!("P{:05}", i + 1), source)
                .map_err(|err| StoreError::Corrupt(format!("{err:?}")))?;
        }
        Ok(selection)
    }

    /// Prépare l'aperçu de toute la séance pour le moteur local. Remplace un aperçu antérieur.
    pub fn prepare_synthesis(
        &mut self,
        book: &Notebook,
        session: &SessionId,
        note: &carnet_core::NoteId,
        profile: Simulation,
    ) -> Result<SynthesisPreview, String> {
        self.pending = None;
        let selection = self
            .session_selection(book, session, note)
            .map_err(|e| e.to_string())?;
        let sources = selection.entries().count();
        let preview = Preview::prepare(self, &selection, &profile).map_err(failure)?;
        let (text, estimated_tokens) = if profile.destination == LOCAL_DESTINATION {
            (preview.parts().concat(), 0)
        } else {
            crate::inference::preview_windows(&preview.sources)
                .map_err(|e| failure(GenerationError::Transport(e)))?
        };
        let shown = SynthesisPreview {
            text,
            estimated_tokens,
            destination: profile.destination.clone(),
            model: profile.model.clone(),
            sources,
            estimated_micro_euros: preview.estimated_micro_euros(),
        };
        self.pending = Some(Pending {
            preview,
            selection,
            profile,
        });
        Ok(shown)
    }

    /// Confirme l'aperçu en attente de cette séance. Sans aperçu, rien ne démarre.
    pub fn confirm_synthesis(&mut self, session: &SessionId, engine: Engine) -> Result<(), String> {
        let pending = match self.pending.take() {
            Some(p) if p.selection.session() == session => p,
            other => {
                self.pending = other;
                return Err(t!(
                    "Aucun aperçu à confirmer pour cette séance.",
                    "No preview to confirm for this session."
                )
                .into());
            }
        };
        match engine {
            Engine::Local(transport) => {
                if pending.profile.destination != LOCAL_DESTINATION {
                    return Err(t!(
                        "Aperçu préparé pour une autre destination.",
                        "This preview was prepared for another destination."
                    )
                    .into());
                }
                self.start_job(
                    pending.preview,
                    &pending.selection,
                    &pending.profile,
                    transport,
                )
                .map_err(failure)
            }
            Engine::Remote(make) => {
                let settings = self
                    .remote_settings()
                    .map_err(|e| e.to_string())?
                    .filter(|s| s.consent)
                    .ok_or(t!(
                        "Voie distante fermée : cochez le consentement dans les réglages.",
                        "Remote provider disabled: tick the consent box in the settings."
                    ))?;
                let endpoint = settings.config.endpoint().ok_or(t!(
                    "Adresse du fournisseur invalide.",
                    "Invalid provider address."
                ))?;
                if pending.profile.destination != endpoint
                    || pending.profile.model != settings.config.model
                {
                    return Err(t!(
                        "Réglages modifiés depuis l’aperçu · préparez-en un nouveau.",
                        "Settings changed since the preview · prepare a new one."
                    )
                    .into());
                }
                let used = self.tokens_this_month().map_err(|e| e.to_string())?;
                let gauge = Arc::new(TokenGauge::metered(
                    settings.monthly_tokens.saturating_sub(used),
                    self.ledger.meter.clone(),
                ));
                let transport = make(settings.config, gauge.clone());
                self.start_with_gauge(
                    pending.preview,
                    &pending.selection,
                    &pending.profile,
                    transport,
                    Some(gauge),
                )
                .map_err(failure)
            }
        }
    }

    /// Préférence locale, `None` si jamais réglée.
    pub fn preference(&self, key: &str) -> Result<Option<String>, StoreError> {
        use rusqlite::OptionalExtension;
        Ok(self
            .conn
            .query_row("SELECT value FROM preferences WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Préférences dont la clé commence par `prefix`, sans le préfixe.
    pub fn preferences_with(&self, prefix: &str) -> Result<Vec<(String, String)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM preferences WHERE substr(key,1,length(?1))=?1")?;
        let rows = stmt.query_map([prefix], |r| {
            let key: String = r.get(0)?;
            Ok((key[prefix.len()..].to_owned(), r.get(1)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn set_preference(&mut self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO preferences(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    pub fn remote_settings(&self) -> Result<Option<RemoteSettings>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT base_url, model, monthly_tokens, consent_utc_ms IS NOT NULL
                 FROM remote_settings WHERE id = 1",
                [],
                |r| {
                    Ok(RemoteSettings {
                        config: RemoteConfig {
                            base_url: r.get(0)?,
                            model: r.get(1)?,
                        },
                        monthly_tokens: r.get::<_, i64>(2)?.max(0) as u64,
                        consent: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// Enregistre les réglages. L'heure du consentement vaut pour le fournisseur réglé à ce
    /// moment : un changement d'adresse ou de modèle la remplace. L'interface décoche la case
    /// dès que l'adresse ou le modèle change.
    pub fn save_remote_settings(
        &mut self,
        settings: &RemoteSettings,
        now_utc_ms: u64,
    ) -> Result<(), StoreError> {
        let same_provider = self.remote_settings()?.is_some_and(|p| {
            p.config.base_url.trim() == settings.config.base_url.trim()
                && p.config.model.trim() == settings.config.model.trim()
        });
        if !same_provider || !settings.consent {
            self.tasks.revoke_remote();
            if self
                .pending
                .as_ref()
                .is_some_and(|p| p.profile.destination != LOCAL_DESTINATION)
            {
                self.pending = None;
            }
            let remote: Vec<_> = self
                .jobs
                .iter()
                .filter(|(_, job)| job.gauge.is_some())
                .map(|(s, _)| s.clone())
                .collect();
            for s in remote {
                self.cancel_job(&s)?;
            }
        }
        if !same_provider {
            self.conn
                .execute("UPDATE remote_settings SET consent_utc_ms = NULL", [])?;
        }
        let consent = settings.consent;
        self.conn.execute(
            "INSERT INTO remote_settings(id, base_url, model, monthly_tokens, consent_utc_ms)
             VALUES (1, ?1, ?2, ?3, CASE WHEN ?4 THEN ?5 END)
             ON CONFLICT(id) DO UPDATE SET base_url=excluded.base_url, model=excluded.model,
               monthly_tokens=excluded.monthly_tokens,
               consent_utc_ms=CASE WHEN ?4 THEN COALESCE(remote_settings.consent_utc_ms, ?5) END",
            params![
                settings.config.base_url.trim(),
                settings.config.model.trim(),
                settings.monthly_tokens.min(i64::MAX as u64) as i64,
                consent,
                now_utc_ms as i64
            ],
        )?;
        Ok(())
    }

    pub fn refuse_synthesis(&mut self, session: &SessionId) {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.selection.session() == session)
            && let Some(pending) = self.pending.take()
        {
            pending.preview.refuse();
        }
    }

    pub fn job_message(&self, session: &SessionId) -> Result<Option<String>, StoreError> {
        if self.jobs.contains_key(session) {
            return Ok(Some(t!("Synthèse en cours…", "Summarizing…").into()));
        }
        Ok(self
            .conn
            .query_row(
                "SELECT message FROM synthesis_jobs WHERE session=?1",
                [session.as_str()],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// Avancement de la synthèse en cours, partagé avec le travailleur.
    pub fn job_progress(&self, session: &SessionId) -> Option<crate::inference::Progress> {
        self.jobs.get(session).map(|j| j.progress.clone())
    }

    pub(super) fn invalidate_note(&self, session: &SessionId, note: &NoteId) {
        if let Some(job) = self.jobs.get(session)
            && job
                .selection
                .entries()
                .any(|(_, s)| matches!(s,SourceRef::Block{note:n,..} if n==note))
        {
            job.progress.stop.cancel();
        }
    }

    pub fn running(&self, session: &SessionId) -> bool {
        self.jobs.contains_key(session)
    }

    /// L'aperçu est consommé, même si sa validation échoue. Le transport appartient
    /// au travailleur. Seul l'écrivain de la base applique le résultat.
    pub fn start_job<T: Transport + Send + Sync + 'static>(
        &mut self,
        preview: Preview,
        selection: &Selection,
        profile: &Simulation,
        transport: Arc<T>,
    ) -> Result<(), GenerationError> {
        self.start_with_gauge(preview, selection, profile, transport, None)
    }

    /// L03 · Tranche d'une réunion en cours, voie locale.
    pub(super) fn start_live(
        &mut self,
        preview: Preview,
        selection: &Selection,
        profile: &Simulation,
        transport: Arc<dyn Transport + Send + Sync>,
    ) -> Result<(), GenerationError> {
        self.start_with_gauge(preview, selection, profile, transport, None)
    }

    fn start_with_gauge(
        &mut self,
        preview: Preview,
        selection: &Selection,
        profile: &Simulation,
        transport: Arc<dyn Transport + Send + Sync>,
        gauge: Option<Arc<TokenGauge>>,
    ) -> Result<(), GenerationError> {
        let session = selection.session();
        if self.running(session) {
            return Err(GenerationError::AlreadyRunning);
        }
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|_| GenerationError::Storage)?;
        let lang = preview.lang;
        let mut request = preview.authorize(self, selection, profile)?;
        if let Some(gauge) = &gauge {
            request.progress.stop = gauge.stop.clone();
        }
        let progress = request.progress.clone();
        // Message laissé si le carnet s'arrête pendant la tentative.
        let interrupted = if profile.destination == LOCAL_DESTINATION {
            local_interrupted()
        } else {
            uncertain()
        };
        let token:String=tx.query_row("INSERT INTO synthesis_jobs(session,token,message) VALUES (?1,lower(hex(randomblob(16))),?2)
            ON CONFLICT(session) DO UPDATE SET token=excluded.token,message=excluded.message RETURNING token",
            params![session.as_str(),interrupted],|r|r.get(0)).map_err(|_|GenerationError::Storage)?;
        tx.commit().map_err(|_| GenerationError::Storage)?;
        self.tasks.watch(
            &progress.stop,
            vec![session.as_str().to_owned()],
            gauge.is_some(),
        );
        let worker = std::thread::Builder::new()
            .name("synthese".into())
            .spawn(move || carnet_core::lang::with(lang, || generate(&*transport, &request)))
            .map_err(|_| GenerationError::Storage)?;
        self.jobs.insert(
            session.clone(),
            Job {
                gauge,
                progress,
                token,
                selection: selection.clone(),
                worker,
            },
        );
        Ok(())
    }

    pub fn cancel_job(&mut self, session: &SessionId) -> Result<bool, StoreError> {
        let Some(job) = self.jobs.get(session) else {
            return Ok(false);
        };
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "UPDATE synthesis_jobs SET message=?3 WHERE session=?1 AND token=?2",
            params![session.as_str(), job.token, cancelled()],
        )?;
        job.progress.stop.cancel();
        tx.commit()?;
        self.jobs.remove(session);
        Ok(true)
    }

    /// Ne jamais attendre la réponse sur le thread d'écriture. Une seconde lecture
    /// est sans effet. Une suppression, une annulation ou un redémarrage invalide le retour.
    pub fn poll_job(&mut self, book: &Notebook, session: &SessionId) -> Result<bool, StoreError> {
        self.account();
        if !self
            .jobs
            .get(session)
            .is_some_and(|j| j.worker.is_finished())
        {
            return Ok(false);
        }
        let job = self.jobs.remove(session).unwrap();
        let outcome = job.worker.join();
        let tx = self.conn.unchecked_transaction()?;
        let current: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM synthesis_jobs WHERE session=?1 AND token=?2)",
            params![session.as_str(), job.token],
            |r| r.get(0),
        )?;
        if !current {
            tx.commit()?;
            return Ok(false);
        }
        let message = match outcome {
            Ok(Err(_)) if job.progress.stop.cancelled() => cancelled().to_owned(),
            Err(_) => uncertain().to_owned(),
            Ok(Err(err)) => failure(err),
            Ok(Ok(items)) => {
                let transcript = self.load_transcript(session)?;
                let resolver = Resolver::new(book, [&transcript]);
                match validate(&job.selection, &resolver, &job.token, items) {
                    Err(_) => t!(
                        "Réponse trop longue · aucun ajout.",
                        "Response too long · nothing was added."
                    )
                    .into(),
                    Ok(report) => {
                        let known = self.standing(book, session)?;
                        let mut repeated = 0;
                        let mut saved = 0;
                        let mut refused = report.refused.len();
                        for v in report.valid {
                            if matches!(
                                resolver.inspect(v.proposal.clone()),
                                carnet_core::Inspection::Unavailable(_)
                            ) {
                                refused += 1;
                                continue;
                            }
                            // Déjà proposée, acceptée ou écartée : ne pas la redemander.
                            if known.iter().any(|k| super::live::repeats(&v.proposal, k)) {
                                repeated += 1;
                                continue;
                            }
                            Self::insert_proposal(&tx, &v.proposal)?;
                            saved += 1;
                        }
                        let mut message = tf!(
                            "Synthèse terminée · {saved} à relire · {refused} refusées",
                            "Summary done · {saved} to review · {refused} rejected"
                        );
                        if repeated > 0 {
                            message.push_str(&tf!(
                                " · {repeated} déjà proposées",
                                " · {repeated} already suggested"
                            ));
                        }
                        message
                    }
                }
            }
        };
        tx.execute(
            "UPDATE synthesis_jobs SET message=?3 WHERE session=?1 AND token=?2",
            params![session.as_str(), job.token, message],
        )?;
        tx.commit()?;
        Ok(true)
    }
}

impl Store {
    /// B06 · Relie la note à une réunion de l'agenda, ou la délie (`None`).
    pub fn link_meeting(
        &mut self,
        note: &carnet_core::NoteId,
        link: Option<&crate::agenda::MeetingLink>,
    ) -> Result<(), StoreError> {
        match link {
            Some(l) => self.conn.execute(
                "INSERT INTO note_meetings (note, uid, start_utc_ms, title) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(note) DO UPDATE SET uid = ?2, start_utc_ms = ?3, title = ?4",
                rusqlite::params![note.as_str(), l.uid, l.start_utc_ms, l.title],
            )?,
            None => self
                .conn
                .execute("DELETE FROM note_meetings WHERE note = ?1", [note.as_str()])?,
        };
        Ok(())
    }

    /// Toutes les notes reliées à une réunion.
    pub fn meeting_links(
        &self,
    ) -> Result<Vec<(carnet_core::NoteId, crate::agenda::MeetingLink)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT note, uid, start_utc_ms, title FROM note_meetings ORDER BY note")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                crate::agenda::MeetingLink {
                    uid: row.get(1)?,
                    start_utc_ms: row.get(2)?,
                    title: row.get(3)?,
                },
            ))
        })?;
        rows.map(|r| {
            let (note, link) = r?;
            Ok((super::parse(carnet_core::NoteId::new, note)?, link))
        })
        .collect()
    }
}

use crate::inference::Stop;
use std::sync::{Weak, atomic::AtomicBool};

/// L'écrivain enregistre les sources au moment de la lecture, avant de rendre le texte.
/// Une réponse déjà dans la file de l'interface reste révocable.
#[derive(Default)]
pub(super) struct Tasks(Vec<Task>);
struct Task {
    stop: Weak<AtomicBool>,
    sessions: Vec<String>,
    remote: bool,
}
impl Tasks {
    fn watch(&mut self, stop: &Stop, sessions: Vec<String>, remote: bool) {
        self.0.retain(|task| task.stop.strong_count() > 0);
        self.0.push(Task {
            stop: Arc::downgrade(&stop.0),
            sessions,
            remote,
        });
    }
    pub(super) fn read(&mut self, sessions: Vec<String>, remote: bool) -> Stop {
        let stop = Stop::default();
        self.watch(&stop, sessions, remote);
        stop
    }
    fn revoke(&mut self, applies: impl Fn(&Task) -> bool) {
        self.0.retain(|task| {
            let Some(flag) = task.stop.upgrade() else {
                return false;
            };
            if applies(task) {
                Stop(flag).cancel();
                false
            } else {
                true
            }
        });
    }
    pub(super) fn revoke_session(&mut self, session: &SessionId) {
        self.revoke(|task| task.sessions.iter().any(|id| id == session.as_str()));
    }
    fn revoke_remote(&mut self) {
        self.revoke(|task| task.remote);
    }
    pub(super) fn close(&mut self) {
        self.revoke(|_| true);
    }
}
impl Drop for Tasks {
    fn drop(&mut self) {
        self.close();
    }
}
