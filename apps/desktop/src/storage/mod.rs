//! Stockage SQLite local des notes confirmées (ADR 006).
//!
//! Le cœur décide, ce module écrit. Une révision n'est publiée dans le carnet en mémoire
//! qu'après validation de sa transaction.

use carnet_core::{t, tf};
mod backup;
mod derived;
mod erasure;
mod jobs;
mod live;
mod recovery;
mod reports;
pub use recovery::Recovery;
pub use reports::{
    ActionSource, InsertedReport, ReportError, ReportLine, ReportProof, ReportState,
};
pub(crate) mod tokens;
pub use jobs::{Engine, RemoteSettings, SynthesisPreview};
pub use live::{LiveStage, LiveState};
pub use saver::KEY_ACCOUNT;
pub use tokens::TokenBalance;
#[cfg(test)]
mod batch_tests;
mod passages;
mod reader;
mod reading;
pub mod relay;
mod saver;
mod search;
#[cfg(test)]
mod timeline_tests;

pub use backup::{Fingerprint, RestoreReport, Staged, create_backup, stage_restore};
pub use erasure::{Erasure, Inventory};
pub use passages::{ChangePassage, Passage};
pub use reader::{Found, Meeting, Reader};
pub use reading::{Reading, ReviewChoice, ReviewPage};
pub use saver::{Ack, Acks, QUEUE_CAPACITY, Request, Saver, SendError};
pub use search::{CorpusPassage, Filter, Hit, HitKind, corpus_query, fts_query};

use std::fs::{DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, NoteDate, NoteError, NoteId, Notebook,
    Pending, ProjectId, Revision, RevisionNumber, SessionId, Visibility,
};
use rusqlite::{Connection, ErrorCode, OptionalExtension, Transaction, params};

const DATABASE: &str = "carnet.sqlite3";

/// Une entrée par version du schéma, jamais modifiée après publication.
const MIGRATIONS: &[&str] = &[
    include_str!("migrations/001_notes.sql"),
    include_str!("migrations/002_verbatim_preuves.sql"),
    include_str!("migrations/003_recherche.sql"),
    include_str!("migrations/004_intervalles.sql"),
    include_str!("migrations/005_passages.sql"),
    include_str!("migrations/006_relecture.sql"),
    include_str!("migrations/007_gabarits.sql"),
    include_str!("migrations/008_synthese.sql"),
    include_str!("migrations/009_voie_distante.sql"),
    include_str!("migrations/010_preferences.sql"),
    include_str!("migrations/011_reunions.sql"),
    include_str!("migrations/012_tokens.sql"),
    include_str!("migrations/013_reports.sql"),
    include_str!("migrations/014_capture.sql"),
    include_str!("migrations/015_report_links.sql"),
    include_str!("migrations/016_chronologie.sql"),
    include_str!("migrations/017_index_notes.sql"),
    include_str!("migrations/018_index_passages.sql"),
];

/// Version du schéma après toutes les migrations.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

#[derive(Debug)]
pub enum StoreError {
    /// Le répertoire existe mais appartient à un autre compte ou reste lisible par d'autres.
    InsecureDirectory(PathBuf),
    /// Base ou journal remplacé par un lien, ou fichier d'un autre compte.
    InsecureFile(PathBuf),
    /// Un autre carnet possède déjà le verrou de ce dossier.
    DirectoryInUse,
    /// La restauration ne peut pas isoler le fichier des lecteurs SQLite.
    CheckpointBusy,
    /// Le renommage a réussi. Ne pas relancer la restauration sans rouvrir le carnet.
    RestorePending(Box<StoreError>),
    /// Base écrite par une version plus récente de l'application.
    NewerSchema(u32),
    /// Base à mettre à niveau par le carnet : un accès en lecture seule ne peut pas la migrer.
    OlderSchema(u32),
    /// Disque ou quota plein : rien n'a été écrit, l'écriture peut être reprise.
    Full,
    /// Séance supprimée, ou verbatim purgé : le résultat tardif est refusé.
    Erased,
    StalePassage,
    StaleReview,
    /// Données lues incohérentes avec les règles du carnet.
    Corrupt(String),
    Io(io::Error),
    Sql(rusqlite::Error),
}

impl StoreError {
    /// Code pour le journal, sans chemin ni contenu.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InsecureDirectory(_) => "dossier_non_prive",
            Self::InsecureFile(_) => "fichier_refuse",
            Self::DirectoryInUse => "deja_ouvert",
            Self::CheckpointBusy => "base_occupee",
            Self::RestorePending(_) => "restauration_a_verifier",
            Self::NewerSchema(_) => "base_plus_recente",
            Self::OlderSchema(_) => "base_a_mettre_a_niveau",
            Self::Full => "disque_plein",
            Self::Erased => "seance_effacee",
            Self::StalePassage => "passage_perime",
            Self::StaleReview => "relecture_perimee",
            Self::Corrupt(_) => "donnees_incoherentes",
            Self::Io(_) => "fichier",
            Self::Sql(_) => "sql",
        }
    }
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::InsecureDirectory(path) => {
                write!(
                    f,
                    "{}",
                    tf!(
                        "répertoire non privé : {}",
                        "folder is not private: {}",
                        path.display()
                    )
                )
            }
            StoreError::InsecureFile(path) => write!(
                f,
                "{}",
                tf!(
                    "fichier refusé, lien ou autre propriétaire : {}",
                    "file refused, link or different owner: {}",
                    path.display()
                )
            ),
            StoreError::DirectoryInUse => write!(
                f,
                "{}",
                t!(
                    "un carnet est déjà ouvert sur ce dossier",
                    "Zveno is already open on this folder"
                )
            ),
            StoreError::CheckpointBusy => write!(
                f,
                "{}",
                t!(
                    "restauration interrompue, fermez les autres accès à la base puis réessayez",
                    "restore interrupted, close anything else using the database and try again"
                )
            ),
            StoreError::RestorePending(err) => write!(
                f,
                "{}",
                tf!(
                    "base remplacée, rouvrez Zveno pour vérifier la restauration ({err})",
                    "database replaced, reopen Zveno to check the restore ({err})"
                )
            ),
            StoreError::NewerSchema(version) => {
                write!(
                    f,
                    "{}",
                    tf!(
                        "base créée par une version plus récente (schéma {version})",
                        "database created by a newer version (schema {version})"
                    )
                )
            }
            StoreError::OlderSchema(_) => write!(
                f,
                "{}",
                t!(
                    "base à mettre à niveau, ouvrez Zveno une fois",
                    "database needs an upgrade, open Zveno once"
                )
            ),
            StoreError::Full => write!(
                f,
                "{}",
                t!(
                    "disque plein, sauvegarde non effectuée",
                    "disk full, not saved"
                )
            ),
            StoreError::StaleReview => write!(
                f,
                "{}",
                t!(
                    "La note, la preuve ou la relecture a changé. Actualisez avant de valider.",
                    "The note, the source or the review has changed. Refresh before accepting."
                )
            ),
            StoreError::StalePassage => {
                write!(
                    f,
                    "{}",
                    t!(
                        "Passage modifié ou indisponible. Rechargez le verbatim.",
                        "Passage changed or unavailable. Reload the transcript."
                    )
                )
            }
            StoreError::Erased => write!(
                f,
                "{}",
                t!(
                    "séance supprimée, résultat ignoré",
                    "session deleted, result ignored"
                )
            ),
            StoreError::Corrupt(reason) => write!(
                f,
                "{}",
                tf!(
                    "base incohérente : {reason}",
                    "inconsistent database: {reason}"
                )
            ),
            StoreError::Io(err) => write!(f, "{err}"),
            StoreError::Sql(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(err: io::Error) -> Self {
        StoreError::Io(err)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(err: rusqlite::Error) -> Self {
        match err.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => {
                crate::log::error("base.disque_plein", &[]);
                StoreError::Full
            }
            _ => {
                // Code étendu de SQLite, jamais son message : il peut citer une valeur.
                if let Some(e) = err.sqlite_error() {
                    let code = e.extended_code.get();
                    crate::log::warn("base.erreur_sql", &[("code", code.into())]);
                }
                StoreError::Sql(err)
            }
        }
    }
}

/// Dossier verrouillé. Un programme annexe en cours de lancement hérite un instant du
/// descripteur : le fermer ne suffit pas. Le dernier détenteur voulu déverrouille, ce qui
/// libère toutes les copies. Une restauration le garde ainsi après la fermeture de la base.
#[derive(Clone)]
struct Lock(std::sync::Arc<Held>);

struct Held(File);

impl Lock {
    fn new(locked: File) -> Self {
        Self(std::sync::Arc::new(Held(locked)))
    }
}

impl std::ops::Deref for Lock {
    type Target = File;
    fn deref(&self) -> &File {
        &self.0.0
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

pub struct Store {
    reports: std::collections::BTreeMap<NoteId, reports::Work>,
    ledger: tokens::Ledger,
    tasks: jobs::Tasks,
    jobs: std::collections::BTreeMap<SessionId, jobs::Job>,
    /// L03 · Passages déjà lus au fil des réunions de ce lancement.
    live: std::collections::BTreeMap<SessionId, live::Seen>,
    /// Aperçu de synthèse montré et pas encore confirmé ni refusé.
    pending: Option<jobs::Pending>,
    conn: Connection,
    // Rust libère les champs dans l'ordre de déclaration. Garder le verrou jusqu'à
    // la fermeture de SQLite, même quand la connexion change pendant une restauration.
    directory: Lock,
}

impl Store {
    /// `$XDG_DATA_HOME/zveno`, sinon `~/.local/share/zveno`.
    pub fn default_dir() -> Option<PathBuf> {
        crate::system::xdg_dir("XDG_DATA_HOME", ".local/share").map(|base| base.join("zveno"))
    }

    /// Crée le répertoire privé seul, avant la base.
    pub fn prepare_dir(dir: &Path) -> Result<(), StoreError> {
        private_dir(dir).map(drop)
    }

    /// Crée au besoin le répertoire (0700) et la base (0600), applique les migrations
    /// puis reconstruit le carnet en revérifiant chaque révision.
    pub fn open(dir: &Path) -> Result<(Store, Notebook), StoreError> {
        let directory = private_dir(dir)?;
        // Sur Linux, verrouiller le dossier lui-même couvre tous ses alias et résiste
        // au remplacement du fichier SQLite. Aucun fichier témoin à nettoyer après crash.
        match directory.try_lock() {
            Ok(()) => Self::open_locked(dir, Lock::new(directory)),
            Err(TryLockError::WouldBlock) => Err(StoreError::DirectoryInUse),
            Err(TryLockError::Error(err)) => Err(err.into()),
        }
    }

    fn open_locked(dir: &Path, directory: Lock) -> Result<(Store, Notebook), StoreError> {
        secure_files(dir)?;
        let recovering = backup::recover_before_open(dir, &directory)?;
        if !recovering {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(dir.join(DATABASE))
            {
                Ok(_) => {}
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
                Err(err) => return Err(err.into()),
            }
        }
        let (store, book) = Self::open_existing(dir, directory)?;
        if recovering {
            store.integrity_check()?;
            backup::finish_recovery(dir, &store.directory)?;
        }
        Ok((store, book))
    }

    /// La disparition d'une copie préparée ne doit jamais initialiser une base vide.
    fn open_existing(dir: &Path, directory: Lock) -> Result<(Store, Notebook), StoreError> {
        let mut conn = Connection::open_with_flags(
            dir.join(DATABASE),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
        if mode != "wal" {
            return Err(StoreError::Corrupt(format!(
                "journal {mode} au lieu de wal"
            )));
        }
        conn.execute_batch(
            "PRAGMA synchronous = FULL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 2000;
             PRAGMA secure_delete = ON;",
        )?;
        migrate(&mut conn)?;
        // Un effacement resté dans le journal, faute d'accès exclusif, s'achève ici.
        truncate_journal(&conn);
        conn.execute(
            "UPDATE token_reservations SET uncertain=1 WHERE uncertain=0",
            [],
        )?;
        conn.execute(
            "UPDATE report_jobs SET state='interrupted' WHERE state='running'",
            [],
        )?;
        conn.execute(
            "UPDATE capture_marks SET interrupted=1 WHERE interrupted=0",
            [],
        )?;
        let notebook = load(&conn, dir)?;
        Ok((
            Store {
                conn,
                directory,
                reports: Default::default(),
                ledger: Default::default(),
                tasks: Default::default(),
                jobs: Default::default(),
                live: Default::default(),
                pending: None,
            },
            notebook,
        ))
    }

    /// Écrit une révision acceptée par le cœur dans une seule transaction.
    pub fn write(&mut self, pending: &Pending) -> Result<(), StoreError> {
        self.write_revision(pending, None)
    }

    fn write_revision(
        &mut self,
        pending: &Pending,
        generation: Option<&str>,
    ) -> Result<(), StoreError> {
        let session = match pending.command() {
            Command::Create { session, .. } | Command::Edit { session, .. } => session,
        };
        if let Command::Edit { note, .. } = pending.command() {
            self.invalidate_note(session, note);
        }
        let tx = self.conn.transaction()?;
        if erasure::is_erased(&tx, session)? {
            return Err(StoreError::Erased);
        }
        let (id, note, author, content) = match pending.command() {
            Command::Create {
                id,
                session,
                note,
                date,
                author,
                content,
            } => {
                tx.execute(
                    "INSERT OR IGNORE INTO sessions (id, started_utc_ms) VALUES (?1, ?2)",
                    params![session.as_str(), date.utc_ms()],
                )?;
                tx.execute(
                    "INSERT INTO notes (id, session, created_utc_ms, offset_minutes, zone)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        note.as_str(),
                        session.as_str(),
                        date.utc_ms(),
                        date.offset_minutes(),
                        date.zone()
                    ],
                )?;
                (id, note, author, content)
            }
            Command::Edit {
                id,
                note,
                author,
                content,
                ..
            } => (id, note, author, content),
        };
        insert_revision(&tx, pending, id, note, author, content)?;
        if let Some(generation) = generation {
            tx.execute(
                "UPDATE report_links SET published=?1, pending=NULL WHERE pending=?1",
                [generation],
            )?;
            let consumed=tx.execute("DELETE FROM report_jobs WHERE note=?1 AND generation=?2 AND state='ready'
                AND NOT EXISTS (SELECT 1 FROM report_sources r WHERE r.generation=?2 AND NOT EXISTS (
                    SELECT 1 FROM segments s WHERE s.session=?3 AND s.id=r.segment AND s.revision=r.revision AND s.stability='final'))",
                params![note.as_str(),generation,session.as_str()])?;
            if consumed != 1 {
                return Err(StoreError::StaleReview);
            }
        }
        search::index_note(&tx, note.as_str())?;
        tx.commit()?;
        Ok(())
    }

    /// Marque une séance terminée. Les autres seront proposées à la reprise.
    pub fn end_session(
        &mut self,
        session: &SessionId,
        ended_utc_ms: i64,
    ) -> Result<(), StoreError> {
        self.finish_capture(session, ended_utc_ms, false)
    }

    /// Séances sans fin enregistrée, de la plus récente à la plus ancienne.
    /// Ne démarre aucun périphérique : la reprise de capture reste une décision de l'utilisateur.
    pub fn unfinished_sessions(&self) -> Result<Vec<SessionId>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM sessions WHERE ended_utc_ms IS NULL ORDER BY started_utc_ms DESC, id",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|id| parse(SessionId::new, id?)).collect()
    }

    /// Note de la dernière révision écrite, pour la reprendre au lancement.
    pub fn last_edited_note(&self) -> Result<Option<NoteId>, StoreError> {
        let id: Option<String> = self
            .conn
            .query_row(
                "SELECT note FROM revisions ORDER BY rowid DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        id.map(|id| parse(NoteId::new, id)).transpose()
    }

    pub fn schema_version(&self) -> Result<u32, StoreError> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    pub fn integrity_check(&self) -> Result<(), StoreError> {
        let result: String = self
            .conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        if result == "ok" {
            Ok(())
        } else {
            Err(StoreError::Corrupt(result))
        }
    }

    /// Plafonne la taille de la base pour cette connexion, afin de rejouer un disque plein.
    pub fn limit_size_to_current(&self, extra_pages: i64) -> Result<(), StoreError> {
        let pages: i64 = self
            .conn
            .query_row("PRAGMA page_count", [], |row| row.get(0))?;
        self.conn.query_row(
            &format!("PRAGMA max_page_count = {}", pages + extra_pages),
            [],
            |_| Ok(()),
        )?;
        Ok(())
    }

    pub fn remove_size_limit(&self) -> Result<(), StoreError> {
        self.conn
            .query_row("PRAGMA max_page_count = 4294967294", [], |_| Ok(()))?;
        Ok(())
    }
}

/// Vide le journal WAL. `false` si un autre accès l'empêche : d'anciens contenus peuvent y
/// rester jusqu'à la prochaine ouverture.
fn truncate_journal(conn: &Connection) -> bool {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        row.get::<_, i64>(0)
    })
    .is_ok_and(|busy| busy == 0)
}

/// Avant toute écriture : la base et ses journaux sont des fichiers ordinaires de ce compte.
/// Des droits trop larges sont resserrés, un lien est refusé sans être suivi.
fn secure_files(dir: &Path) -> Result<(), StoreError> {
    // SAFETY: geteuid ne prend aucun argument et ne modifie pas le processus.
    let me = unsafe { libc::geteuid() };
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let path = dir.join(format!("{DATABASE}{suffix}"));
        let meta = match path.symlink_metadata() {
            Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
            meta => meta?,
        };
        if !meta.is_file() || meta.uid() != me {
            return Err(StoreError::InsecureFile(path));
        }
        if meta.permissions().mode() & 0o077 != 0 {
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok(())
}

pub(crate) fn private_dir(dir: &Path) -> Result<File, StoreError> {
    if let Some(parent) = dir.parent() {
        std::fs::create_dir_all(parent)?;
    }
    match DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(err.into()),
    }
    check_private(dir)
}

/// Refuse un dossier d'un autre compte ou lisible par d'autres, sans rien créer.
fn check_private(dir: &Path) -> Result<File, StoreError> {
    let directory = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY)
        .open(dir)?;
    let meta = directory.metadata()?;
    // SAFETY: geteuid ne prend aucun argument et ne modifie pas le processus.
    let me = unsafe { libc::geteuid() };
    if meta.uid() != me || meta.permissions().mode() & 0o077 != 0 {
        return Err(StoreError::InsecureDirectory(dir.to_path_buf()));
    }
    Ok(directory)
}

/// Préférence du poste, `None` si jamais réglée.
fn preference(conn: &Connection, key: &str) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row("SELECT value FROM preferences WHERE key=?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let version: u32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version as usize > MIGRATIONS.len() {
        return Err(StoreError::NewerSchema(version));
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.execute_batch(&format!("PRAGMA user_version = {}", index + 1))?;
        tx.commit()?;
    }
    Ok(())
}

fn insert_revision(
    tx: &Transaction<'_>,
    pending: &Pending,
    command: &CommandId,
    note: &NoteId,
    author: &AuthorId,
    content: &Content,
) -> Result<(), StoreError> {
    let number = pending.revision().get() as i64;
    tx.execute(
        "INSERT INTO revisions (note, number, parent, author, command, title, project)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            note.as_str(),
            number,
            pending.parent().map(|parent| parent.get() as i64),
            author.as_str(),
            command.as_str(),
            content.title,
            content.project.as_ref().map(ProjectId::as_str),
        ],
    )?;
    let mut stmt = tx.prepare(
        "INSERT INTO blocks (note, revision, position, id, text, visibility)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for (position, block) in content.blocks.iter().enumerate() {
        stmt.execute(params![
            note.as_str(),
            number,
            position as i64,
            block.id.as_str(),
            block.text,
            match block.visibility {
                Visibility::Private => "private",
                Visibility::Shareable => "shareable",
            },
        ])?;
    }
    Ok(())
}

/// Rejoue chaque révision dans les règles du cœur : une incohérence empêche l'ouverture.
/// Relit une ancienne révision par un accès bref en lecture seule. Aucune connexion ne reste
/// ouverte : une restauration exige l'accès exclusif à la base.
struct Archive(PathBuf);

impl carnet_core::History for Archive {
    fn revision(&self, note: &NoteId, number: RevisionNumber) -> Option<Revision> {
        let conn = Connection::open_with_flags(
            &self.0,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        conn.busy_timeout(std::time::Duration::from_secs(2)).ok()?;
        read_revision(&conn, note, number.get() as i64).ok()
    }
}

fn read_revision(conn: &Connection, note: &NoteId, number: i64) -> Result<Revision, StoreError> {
    let (author, command, title, project) = conn
        .prepare_cached(
            "SELECT author, command, title, project FROM revisions WHERE note = ?1 AND number = ?2",
        )?
        .query_row(params![note.as_str(), number], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })?;
    let mut blocks = conn.prepare_cached(
        "SELECT id, text, visibility FROM blocks
         WHERE note = ?1 AND revision = ?2 ORDER BY position",
    )?;
    let blocks = blocks
        .query_map(params![note.as_str(), number], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .map(|row| {
            let (id, text, visibility) = row?;
            Ok(Block {
                id: parse(BlockId::new, id)?,
                text,
                visibility: match visibility.as_str() {
                    "private" => Visibility::Private,
                    "shareable" => Visibility::Shareable,
                    other => return Err(StoreError::Corrupt(format!("visibilité {other}"))),
                },
            })
        })
        .collect::<Result<_, StoreError>>()?;
    Ok(Revision::restored(
        derived::revision_number(number)?,
        parse(AuthorId::new, author)?,
        parse(CommandId::new, command)?,
        Content {
            title,
            project: project.map(|p| parse(ProjectId::new, p)).transpose()?,
            blocks,
        },
    ))
}

/// Charge la révision courante de chaque note et l'identité des commandes déjà appliquées.
fn load(conn: &Connection, dir: &Path) -> Result<Notebook, StoreError> {
    let mut notebook = Notebook::with_history(Box::new(Archive(dir.join(DATABASE))));
    for session in erasure::erased_sessions(conn)? {
        notebook.erase_session(&session);
    }
    let mut notes = conn.prepare(
        "SELECT id, session, created_utc_ms, offset_minutes, zone FROM notes ORDER BY rowid",
    )?;
    let mut commands =
        conn.prepare("SELECT number, command FROM revisions WHERE note = ?1 ORDER BY number")?;
    let rows = notes.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i16>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    for row in rows {
        let (note, session, utc_ms, offset, zone) = row?;
        let note = parse(NoteId::new, note)?;
        let session = parse(SessionId::new, session)?;
        let date = NoteDate::new(utc_ms, offset, zone).map_err(corrupt)?;
        let mut applied = Vec::new();
        for row in commands.query_map([note.as_str()], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })? {
            let (number, command) = row?;
            if number != applied.len() as i64 + 1 {
                return Err(StoreError::Corrupt(format!(
                    "révision {number} de {} hors séquence",
                    note.as_str()
                )));
            }
            applied.push(parse(CommandId::new, command)?);
        }
        if applied.is_empty() {
            return Err(StoreError::Corrupt(format!(
                "note {} sans révision",
                note.as_str()
            )));
        }
        let current = read_revision(conn, &note, applied.len() as i64)?;
        notebook
            .restore(session, note, date, current, applied)
            .map_err(corrupt)?;
    }
    Ok(notebook)
}

fn parse<T>(make: fn(String) -> Result<T, NoteError>, value: String) -> Result<T, StoreError> {
    make(value).map_err(corrupt)
}

fn corrupt(err: NoteError) -> StoreError {
    StoreError::Corrupt(format!("{err:?}"))
}
