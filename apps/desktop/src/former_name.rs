//! Restes de l'ancien nom de l'application, `edwin-granola` : lanceur de session et trousseau.
use std::path::Path;

use crate::autostart;

pub const FORMER: &str = "edwin-granola";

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
