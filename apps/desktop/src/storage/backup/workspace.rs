//! Une préparation par rapport. Le verrou distingue une préparation vivante d'un
//! répertoire abandonné par un processus interrompu, y compris au redémarrage.

use super::{DATABASE, STAGING, Store, StoreError, private_dir};
use crate::storage::Lock;
use carnet_core::Notebook;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const PREFIX: &str = "edwin-";
const OWNER: &str = ".preparation-carnet-v1";
pub(super) const PREVIOUS: &str = "precedente.sqlite3";

pub(super) struct Workspace {
    pub path: PathBuf,
    pub directory: Lock,
}

impl Workspace {
    pub fn new(active: &Path) -> Result<Self, StoreError> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = active.join(STAGING);
        if root.is_symlink() {
            return Err(StoreError::InsecureDirectory(root));
        }
        private_dir(&root)?;
        loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("{PREFIX}{}-{id}", std::process::id()));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {
                    let workspace = Self::lock(path)?;
                    OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(workspace.path.join(OWNER))?
                        .sync_all()?;
                    workspace.directory.sync_all()?;
                    return Ok(workspace);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn lock(path: PathBuf) -> Result<Self, StoreError> {
        let directory = File::open(&path)?;
        match directory.try_lock() {
            Ok(()) => Ok(Self {
                path,
                directory: Lock::new(directory),
            }),
            Err(TryLockError::WouldBlock) => Err(StoreError::DirectoryInUse),
            Err(TryLockError::Error(err)) => Err(err.into()),
        }
    }

    pub fn open(&self) -> Result<(Store, Notebook), StoreError> {
        Store::open_existing(&self.path, self.directory.clone())
    }

    pub fn clean_interrupted(active: &Path) -> Result<(), StoreError> {
        let root = active.join(STAGING);
        if !root.try_exists()? || root.is_symlink() {
            return Ok(());
        }
        private_dir(&root)?;
        for entry in fs::read_dir(&root)? {
            let entry = entry?;
            if !entry.file_type()?.is_dir()
                || !entry.file_name().to_string_lossy().starts_with(PREFIX)
                || !entry.path().join(OWNER).is_file()
            {
                continue;
            }
            match Self::lock(entry.path()) {
                Ok(abandoned) => drop(abandoned),
                Err(StoreError::DirectoryInUse) => (),
                Err(StoreError::Io(e)) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let (Ok(locked), Ok(current)) = (self.directory.metadata(), self.path.symlink_metadata())
        else {
            return;
        };
        if (locked.dev(), locked.ino()) != (current.dev(), current.ino()) {
            return;
        }
        // Ne jamais supprimer récursivement un répertoire partagé entre préparations.
        for suffix in ["-wal", "-shm", "-journal", ""] {
            let _ = fs::remove_file(self.path.join(format!("{DATABASE}{suffix}")));
        }
        let _ = fs::remove_file(self.path.join(PREVIOUS));
        let _ = fs::remove_file(self.path.join(OWNER));
        let _ = fs::remove_dir(&self.path);
        if let Some(root) = self.path.parent() {
            let _ = fs::remove_dir(root);
        }
    }
}
