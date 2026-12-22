//! B01 · Lancement à l'ouverture de session (XDG autostart), en arrière-plan.
//! Le fichier n'est écrit ou retiré que sur une action explicite de l'utilisateur.
use std::path::{Path, PathBuf};

pub const FILE: &str = "zveno.desktop";
/// Option du carnet : démarrer fenêtre masquée quand l'icône de la barre du haut existe.
pub const BACKGROUND_FLAG: &str = "--arriere-plan";

/// `$XDG_CONFIG_HOME/autostart`, sinon `~/.config/autostart`.
pub fn dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|c| c.join("autostart"))
}

pub fn enabled_in(dir: &Path) -> bool {
    dir.join(FILE).is_file()
}

/// Commande lancée : le lanceur installé par le paquet s'il existe, sinon ce programme.
pub fn program() -> String {
    let installed = Path::new("/usr/bin/zveno");
    if installed.is_file() {
        return installed.display().to_string();
    }
    std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "zveno".into())
}

pub fn entry(program: &str) -> String {
    // Échappement des espaces et caractères réservés selon la spécification Desktop Entry.
    let quoted = if program.contains([' ', '"', '\\', '$', '`']) {
        format!(
            "\"{}\"",
            program
                .replace('\\', "\\\\\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$")
                .replace('`', "\\`")
        )
    } else {
        program.to_owned()
    };
    format!(
        "[Desktop Entry]\nType=Application\nName=Zveno\nComment=Meeting notes, in the background\nComment[fr]=Prise de notes de réunion, en arrière-plan\nExec={quoted} {BACKGROUND_FLAG}\nIcon=zveno\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

pub fn set_in(dir: &Path, on: bool, program: &str) -> std::io::Result<()> {
    let path = dir.join(FILE);
    if on {
        std::fs::create_dir_all(dir)?;
        std::fs::write(path, entry(program))
    } else {
        match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ecrit_puis_retire_le_lanceur() {
        let dir = std::env::temp_dir().join(format!("carnet-autostart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!enabled_in(&dir));
        set_in(&dir, true, "/opt/mon carnet/zveno").unwrap();
        assert!(enabled_in(&dir));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(text.contains("Exec=\"/opt/mon carnet/zveno\" --arriere-plan\n"));
        set_in(&dir, false, "").unwrap();
        assert!(!enabled_in(&dir));
        // Retirer un lanceur absent n'est pas une erreur.
        set_in(&dir, false, "").unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
