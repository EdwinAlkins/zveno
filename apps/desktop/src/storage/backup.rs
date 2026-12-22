//! Sauvegarde cohérente et restauration isolée (D04, ADR 006).
//!
//! La copie se fait par une connexion de lecture distincte : elle peut avoir lieu pendant
//! que le thread d'écriture travaille. La restauration est préparée dans un répertoire de
//! travail, contrôlée, migrée, puis les suppressions faites depuis la copie y sont rejouées.
//! La base active n'est remplacée qu'à la demande explicite, après lecture du rapport.

#[cfg(test)]
mod tests;
mod workspace;

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use carnet_core::{Notebook, SessionId};
use rusqlite::{Connection, OpenFlags};

use super::{DATABASE, Erasure, MIGRATIONS, Store, StoreError, parse, private_dir};
use workspace::{PREVIOUS, Workspace};

const STAGING: &str = "restauration";
const PENDING: &str = ".restauration-en-cours";
const FINGERPRINT_SUFFIX: &str = ".empreinte";

// Points de coupure des tests en sous-processus. Aucun pilotage externe dans l'application.
macro_rules! step {
    ($name:literal) => {
        #[cfg(test)]
        tests::at_step($name)?;
    };
}

/// Contrôle du contenu de la copie, au-delà de la structure vérifiée par SQLite.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fingerprint {
    /// Empreinte présente et identique : aucun octet modifié depuis la copie.
    Verified,
    /// Copie sans empreinte, par exemple déplacée à la main : un contenu abîmé passerait inaperçu.
    Missing,
}

/// Ce qu'il faut savoir avant de remplacer la base active.
#[derive(Debug)]
pub struct RestoreReport {
    pub backup_schema: u32,
    pub fingerprint: Fingerprint,
    pub sessions: usize,
    pub notes: usize,
    /// Suppressions faites dans la base active après la copie, réappliquées à la copie.
    pub erasures_replayed: Vec<(SessionId, Erasure)>,
    /// Séances sans fin dans la copie : rien n'est relancé, la reprise reste manuelle.
    pub unfinished_sessions: Vec<SessionId>,
}

/// Restauration prête, pas encore appliquée. L'abandonner laisse la base active intacte.
pub struct Staged {
    active_dir: PathBuf,
    workspace: Workspace,
    report: RestoreReport,
}

/// Copie cohérente de la base active vers `dest`, fichier neuf en 0600 dans un répertoire privé.
pub fn create_backup(active_dir: &Path, dest: &Path) -> Result<u64, StoreError> {
    if let Some(parent) = dest.parent() {
        private_dir(parent)?;
    }
    // Fichier vide créé en 0600 avant que SQLite ne l'écrive : aucun instant en lecture libre.
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dest)?;
    let conn = Connection::open_with_flags(
        active_dir.join(DATABASE),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let target = dest
        .to_str()
        .ok_or_else(|| StoreError::Io(io::Error::other("chemin de sauvegarde non UTF-8")))?;
    if let Err(err) = conn.execute("VACUUM INTO ?1", [target]) {
        let _ = std::fs::remove_file(dest);
        return Err(err.into());
    }
    let (hash, size) = fnv1a64(File::open(dest)?)?;
    let mut manifest = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(fingerprint_path(dest))?;
    io::Write::write_all(
        &mut manifest,
        format!("fnv1a64 {hash:016x} {size}\n").as_bytes(),
    )?;
    manifest.sync_all()?;
    Ok(size)
}

fn fingerprint_path(backup: &Path) -> PathBuf {
    let mut name = backup.as_os_str().to_owned();
    name.push(FINGERPRINT_SUFFIX);
    PathBuf::from(name)
}

/// Empreinte non cryptographique : détecte une corruption accidentelle, pas une falsification.
/// Lue par morceaux : une copie peut dépasser la mémoire disponible. Rend aussi la taille.
fn fnv1a64(mut source: impl io::Read) -> io::Result<(u64, u64)> {
    let mut buffer = vec![0u8; 1 << 16];
    let (mut hash, mut size) = (0xcbf2_9ce4_8422_2325_u64, 0);
    loop {
        let n = match source.read(&mut buffer) {
            Ok(0) => return Ok((hash, size)),
            Ok(n) => n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        size += n as u64;
        for byte in &buffer[..n] {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

fn check_fingerprint(backup: &Path, copy: &Path) -> Result<Fingerprint, StoreError> {
    let manifest = match std::fs::read_to_string(fingerprint_path(backup)) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Fingerprint::Missing),
        Err(err) => return Err(err.into()),
    };
    let (hash, size) = fnv1a64(File::open(copy)?)?;
    let expected = format!("fnv1a64 {hash:016x} {size}");
    if manifest.trim() != expected {
        return Err(StoreError::Corrupt(
            "empreinte de la copie différente".into(),
        ));
    }
    Ok(Fingerprint::Verified)
}

/// Écrit dans un fichier neuf et privé, sans hériter des droits du fichier importé.
fn copy_synced(source: &Path, target: &Path) -> Result<(), StoreError> {
    let mut source = File::open(source)?;
    let mut target = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(target)?;
    io::copy(&mut source, &mut target)?;
    target.sync_all()?;
    Ok(())
}

/// Prépare la restauration de `backup` sans toucher à la base active.
pub fn stage_restore(active_dir: &Path, backup: &Path) -> Result<Staged, StoreError> {
    private_dir(active_dir)?;
    let workspace = Workspace::new(active_dir)?;
    let copy = workspace.path.join(DATABASE);
    copy_synced(backup, &copy)?;
    step!("copie");
    // Examiner les octets qui seront effectivement restaurés, même si la source change.
    let fingerprint = check_fingerprint(backup, &copy)?;
    let backup_schema = check_backup(&copy)?;
    let (mut store, _) = workspace.open()?;
    let erasures_replayed = replay_erasures(active_dir, &mut store)?;
    store.integrity_check()?;
    let count = |sql| {
        store
            .conn
            .query_row(sql, [], |row| Ok(row.get::<_, i64>(0)? as usize))
    };
    let report = RestoreReport {
        backup_schema,
        fingerprint,
        sessions: count("SELECT count(*) FROM sessions")?,
        notes: count("SELECT count(*) FROM notes")?,
        erasures_replayed,
        unfinished_sessions: store.unfinished_sessions()?,
    };
    step!("rapport");
    Ok(Staged {
        active_dir: active_dir.to_path_buf(),
        workspace,
        report,
    })
}

/// TRUNCATE signale un lecteur bloquant dans la ligne de résultat, même si la requête
/// a réussi. Le retour au journal classique exige ensuite l'exclusivité de SQLite.
/// SQLite ferme lui-même ses fichiers annexes avant le changement de nom.
fn close_for_replace(store: Store, path: &Path) -> Result<(), StoreError> {
    let status: (i64, i64, i64) =
        store
            .conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
    if status != (0, 0, 0) {
        return Err(StoreError::CheckpointBusy);
    }
    let mode: String = store
        .conn
        .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    if mode != "delete" {
        return Err(StoreError::CheckpointBusy);
    }
    store.conn.close().map_err(|(_, err)| err)?;
    File::open(path)?.sync_all()?;
    Ok(())
}

impl Staged {
    pub fn report(&self) -> &RestoreReport {
        &self.report
    }

    /// Libère uniquement le répertoire de cette préparation.
    pub fn abandon(self) {
        drop(self);
    }

    /// Conserve une copie indépendante de l'ancienne base. Un seul renommage
    /// détermine laquelle des deux versions sera relue après une interruption.
    pub fn commit(
        self,
        active: Store,
        now_utc_ms: i64,
    ) -> Result<(Store, Notebook, PathBuf), StoreError> {
        let dir = &self.active_dir;
        let locked = active.directory.metadata()?;
        let target = fs::metadata(dir)?;
        if (locked.dev(), locked.ino()) != (target.dev(), target.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "autre dossier de restauration",
            )
            .into());
        }
        let directory = active.directory.clone();
        step!("verrou");

        let active_db = dir.join(DATABASE);
        let candidate = self.workspace.path.join(DATABASE);
        // Une copie vidée depuis le rapport ne doit pas être migrée comme une base neuve.
        check_backup(&candidate)?;
        let (mut staged, _) = self.workspace.open()?;
        replay_erasures(dir, &mut staged)?;
        staged.keep_token_floor(&active)?;
        staged.integrity_check()?;
        step!("suppressions");
        close_for_replace(staged, &candidate)?;
        self.workspace.directory.sync_all()?;
        step!("copie-fermee");
        close_for_replace(active, &active_db)?;
        directory.sync_all()?;
        step!("base-fermee");

        // Ne pas lier directement la base active à l'archive. Une panne avant
        // le renommage laisserait les deux chemins partager les écritures futures.
        let previous = self.workspace.path.join(PREVIOUS);
        let replaced = dir.join(format!("remplacee-{now_utc_ms}.sqlite3"));
        copy_synced(&active_db, &previous)?;
        step!("archive-copiee");
        // hard_link publie une copie complète sans écraser une archive homonyme.
        fs::hard_link(&previous, &replaced)?;
        fs::hard_link(&previous, dir.join(PENDING))?;
        directory.sync_all()?;
        step!("secours-durable");

        fs::rename(&candidate, &active_db)?;
        let (store, book) = self
            .finish_installation(directory)
            .map_err(|err| StoreError::RestorePending(Box::new(err)))?;
        Ok((store, book, replaced))
    }

    fn finish_installation(&self, directory: super::Lock) -> Result<(Store, Notebook), StoreError> {
        step!("remplacement");
        directory.sync_all()?;
        self.workspace.directory.sync_all()?;
        step!("dossiers-synchronises");

        // Même validation et même finalisation qu'après redémarrage.
        Store::open_locked(&self.active_dir, directory)
    }
}

/// Sous le verrou du dossier, avant toute création de base. Le témoin est un
/// second nom de l'archive synchronisée. La version déjà en place fait foi.
pub(super) fn recover_before_open(dir: &Path, directory: &File) -> Result<bool, StoreError> {
    let active = dir.join(DATABASE);
    let pending = dir.join(PENDING);
    let recovering = pending.try_exists()?;
    if recovering {
        step!("reprise");
        if !active.try_exists()? {
            // Cas défensif. Une interruption du renommage atomique laisse normalement
            // toujours un fichier actif. Ne jamais associer un WAL inconnu au secours.
            ensure_no_journal(dir)?;
            check_backup(&pending)?;
            let workspace = Workspace::new(dir)?;
            let copy = workspace.path.join(DATABASE);
            copy_synced(&pending, &copy)?;
            fs::rename(copy, &active)?;
            directory.sync_all()?;
            workspace.directory.sync_all()?;
            step!("secours-recopie");
        }
        check_backup(&active)?;
    } else if !active.try_exists()? {
        ensure_no_journal(dir)?;
        // Une ancienne version pouvait s'arrêter entre deux renommages. Sans
        // témoin, choisir arbitrairement une archive pourrait annuler une purge.
        for entry in fs::read_dir(dir)? {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("remplacee-") && name.ends_with(".sqlite3") {
                return Err(StoreError::Corrupt(
                    "base active absente après restauration, vérifier les copies remplacee-*.sqlite3".into(),
                ));
            }
        }
    }
    Workspace::clean_interrupted(dir)?;
    Ok(recovering)
}

fn ensure_no_journal(dir: &Path) -> Result<(), StoreError> {
    for suffix in ["-wal", "-shm", "-journal"] {
        if dir.join(format!("{DATABASE}{suffix}")).try_exists()? {
            return Err(StoreError::Corrupt(
                "journal SQLite sans base active".into(),
            ));
        }
    }
    Ok(())
}

pub(super) fn finish_recovery(dir: &Path, directory: &File) -> Result<(), StoreError> {
    // Au redémarrage, la coupure a pu précéder le premier sync du renommage.
    directory.sync_all()?;
    step!("verification");
    fs::remove_file(dir.join(PENDING))?;
    directory.sync_all()?;
    step!("fin");
    Ok(())
}

/// Contrôle en lecture seule du format SQLite, de l'intégrité et de la version.
fn check_backup(backup: &Path) -> Result<u32, StoreError> {
    let conn = Connection::open_with_flags(
        backup,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let integrity: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        return Err(StoreError::Corrupt(integrity));
    }
    let version: u32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version == 0 {
        return Err(StoreError::Corrupt("fichier sans schéma du carnet".into()));
    }
    if version as usize > MIGRATIONS.len() {
        return Err(StoreError::NewerSchema(version));
    }
    Ok(version)
}

/// Applique à `staged` chaque suppression enregistrée dans la base active.
fn replay_erasures(
    active_dir: &Path,
    staged: &mut Store,
) -> Result<Vec<(SessionId, Erasure)>, StoreError> {
    let active = Connection::open_with_flags(
        active_dir.join(DATABASE),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let mut stmt = active.prepare(
        "SELECT session, mode, requested_utc_ms FROM erasures ORDER BY requested_utc_ms, session",
    )?;
    let marks = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let mut replayed = Vec::new();
    for (session, mode, at) in marks {
        let session = parse(SessionId::new, session)?;
        let mode = match mode.as_str() {
            "seance" => Erasure::Session,
            _ => Erasure::Verbatim,
        };
        let already: bool = staged.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM erasures WHERE session = ?1 AND mode = ?2)",
            rusqlite::params![
                session.as_str(),
                match mode {
                    Erasure::Session => "seance",
                    Erasure::Verbatim => "verbatim",
                }
            ],
            |r| r.get(0),
        )?;
        if !already {
            staged.erase(&session, mode, at)?;
            replayed.push((session, mode));
        }
    }
    let schema: u32 = active.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if schema >= 5 {
        let mut removed = active.prepare("SELECT session,id FROM removed_segments")?;
        let mut rows = removed.query([])?;
        let tx = staged.conn.transaction()?;
        while let Some(row) = rows.next()? {
            super::passages::remove(&tx, &row.get::<_, String>(0)?, &row.get::<_, String>(1)?)?;
        }
        tx.commit()?;
    }
    Ok(replayed)
}
