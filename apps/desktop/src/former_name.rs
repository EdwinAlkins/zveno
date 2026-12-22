//! Reprise des données créées sous l'ancien nom de l'application, `edwin-granola`.
//!
//! Au premier lancement sous le nom Zveno, le dossier de données et le lancement à
//! l'ouverture de session changent de nom. Les secrets du trousseau suivent à leur première
//! lecture, voir [`crate::inference::KeyringSecrets::app`]. Rien n'est copié ni fusionné : si le nouveau dossier
//! existe déjà, l'ancien reste intact.
use std::fs::{File, TryLockError};
use std::path::Path;

use crate::autostart;
use crate::storage::StoreError;

pub const FORMER: &str = "edwin-granola";
const FORMER_IFACE: &str = "io.github.edwin_granola.Carnet";

/// Renomme l'ancien dossier voisin de `dir`. Vrai s'il a été repris.
/// Refuse tant que l'ancienne application est ouverte : son verrou du dossier, ou son nom
/// D-Bus pour les versions antérieures au verrou (C08).
pub fn adopt_data(dir: &Path) -> Result<bool, StoreError> {
    adopt_data_unless(dir, crate::instance::name_taken)
}

fn adopt_data_unless(dir: &Path, name_taken: impl Fn(&str) -> bool) -> Result<bool, StoreError> {
    let former = dir.with_file_name(FORMER);
    if dir.symlink_metadata().is_ok() || !former.is_dir() {
        return Ok(false);
    }
    let lock = File::open(&former)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Err(StoreError::DirectoryInUse),
        Err(TryLockError::Error(err)) => return Err(err.into()),
    }
    let key = std::fs::canonicalize(&former)?;
    if name_taken(&crate::instance::bus_name_for(FORMER_IFACE, &key)) {
        return Err(StoreError::DirectoryInUse);
    }
    std::fs::rename(&former, dir)?;
    Ok(true)
}

/// Remplace le lanceur de session de l'ancien nom, en gardant le choix de l'utilisateur.
pub fn adopt_autostart(dir: &Path, program: &str) -> std::io::Result<()> {
    let former = dir.join(format!("{FORMER}.desktop"));
    let text = match std::fs::read_to_string(&former) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let disabled = text
        .lines()
        .any(|l| matches!(l.trim(), "X-GNOME-Autostart-enabled=false" | "Hidden=true"));
    if !disabled && !autostart::enabled_in(dir) {
        autostart::set_in(dir, true, program)?;
    }
    std::fs::remove_file(former)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("zveno-nom-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reprend_l_ancien_dossier_une_seule_fois() {
        let base = temp("reprise");
        let (old, new) = (base.join(FORMER), base.join("zveno"));
        assert!(!adopt_data_unless(&new, |_| false).unwrap());
        assert!(!new.exists());

        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("carnet.sqlite3"), "notes").unwrap();
        assert!(adopt_data_unless(&new, |_| false).unwrap());
        assert!(!old.exists());
        assert_eq!(
            std::fs::read_to_string(new.join("carnet.sqlite3")).unwrap(),
            "notes"
        );

        // Un ancien dossier recréé ensuite n'écrase jamais le nouveau.
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("carnet.sqlite3"), "autre").unwrap();
        assert!(!adopt_data_unless(&new, |_| false).unwrap());
        assert!(old.join("carnet.sqlite3").exists());
        assert_eq!(
            std::fs::read_to_string(new.join("carnet.sqlite3")).unwrap(),
            "notes"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn refuse_tant_que_l_ancienne_application_est_ouverte() {
        let base = temp("ouverte");
        let (old, new) = (base.join(FORMER), base.join("zveno"));
        std::fs::create_dir(&old).unwrap();

        let holder = File::open(&old).unwrap();
        holder.lock().unwrap();
        assert!(matches!(
            adopt_data_unless(&new, |_| false),
            Err(StoreError::DirectoryInUse)
        ));
        drop(holder);

        let seen = |name: &str| name.starts_with("io.github.edwin_granola.Carnet.d");
        assert!(matches!(
            adopt_data_unless(&new, seen),
            Err(StoreError::DirectoryInUse)
        ));
        assert!(old.exists() && !new.exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn lancement_de_session_repris_selon_le_choix_precedent() {
        let dir = temp("session");
        let old = dir.join("edwin-granola.desktop");
        adopt_autostart(&dir, "/usr/bin/zveno").unwrap();
        assert!(!autostart::enabled_in(&dir));

        std::fs::write(&old, "[Desktop Entry]\nX-GNOME-Autostart-enabled=true\n").unwrap();
        adopt_autostart(&dir, "/usr/bin/zveno").unwrap();
        assert!(autostart::enabled_in(&dir) && !old.exists());

        autostart::set_in(&dir, false, "").unwrap();
        std::fs::write(&old, "[Desktop Entry]\nX-GNOME-Autostart-enabled=false\n").unwrap();
        adopt_autostart(&dir, "/usr/bin/zveno").unwrap();
        assert!(!autostart::enabled_in(&dir) && !old.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
