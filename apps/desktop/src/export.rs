//! Écriture d'un export Markdown dans le dossier choisi (D03).
//!
//! Aucun fichier existant n'est écrasé. Le texte est d'abord écrit dans un fichier temporaire
//! caché du même dossier. Il est ensuite lié sous son nom final par `link`, qui échoue si ce
//! nom existe : la création est atomique et sans remplacement. Une écriture interrompue ne
//! laisse jamais de fichier final partiel.

use carnet_core::{t, tf};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Longueur maximale du nom sans l'extension, en caractères.
pub const MAX_NAME_CHARS: usize = 80;
/// Nombre maximal de suffixes « (n) » essayés avant d'abandonner.
pub const MAX_COPIES: u32 = 999;

#[derive(Debug)]
pub enum ExportError {
    /// Le dossier n'existe pas ou n'est pas un dossier.
    NotADirectory(PathBuf),
    /// Écriture refusée ou interrompue. Aucun fichier final n'a été créé.
    Write(io::Error),
    /// Tous les noms de `nom.md` à `nom (999).md` existent déjà.
    NoFreeName,
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotADirectory(p) => write!(
                f,
                "{}",
                tf!("{} n'est pas un dossier", "{} is not a folder", p.display())
            ),
            Self::Write(err) => write!(
                f,
                "{}",
                tf!(
                    "écriture impossible, aucun fichier créé : {err}",
                    "could not write, no file created: {err}"
                )
            ),
            Self::NoFreeName => write!(
                f,
                "{}",
                t!(
                    "aucun nom libre pour l'export",
                    "no free name for the export"
                )
            ),
        }
    }
}

/// Résultat à montrer : le fichier créé, et s'il a fallu un autre nom que le nom prévu.
#[derive(Debug, PartialEq, Eq)]
pub struct Written {
    pub path: PathBuf,
    pub renamed: bool,
}

/// Nom de fichier sûr : sans séparateur, caractère de contrôle ni point initial. Ce n'est
/// jamais `.` ni `..`, et la longueur est limitée.
pub fn safe_name(title: &str) -> String {
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = collapsed
        .trim_start_matches(['.', '-', ' '])
        .trim_end_matches(['.', ' ']);
    let name: String = trimmed.chars().take(MAX_NAME_CHARS).collect();
    let name = name.trim_end_matches(['.', ' ']).to_owned();
    if name.is_empty() {
        "note".to_owned()
    } else {
        name
    }
}

/// Écrit `text` sous `dir/nom.md`, ou `nom (2).md`… si le nom est pris.
pub fn write(dir: &Path, name: &str, text: &str) -> Result<Written, ExportError> {
    write_with(dir, name, |file| file.write_all(text.as_bytes()))
}

/// Comme `write`, avec un écrivain fourni. Sert aussi à simuler une interruption en test.
pub fn write_with(
    dir: &Path,
    name: &str,
    fill: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> Result<Written, ExportError> {
    if !dir.is_dir() {
        return Err(ExportError::NotADirectory(dir.to_owned()));
    }
    let base = safe_name(name);
    let temp = dir.join(format!(".{base}.md.{}.partiel", std::process::id()));
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        fill(&mut file)?;
        file.sync_all()
    })();
    if let Err(err) = result {
        let _ = fs::remove_file(&temp);
        return Err(ExportError::Write(err));
    }
    let outcome = (1..=MAX_COPIES).find_map(|n| {
        let candidate = if n == 1 {
            dir.join(format!("{base}.md"))
        } else {
            dir.join(format!("{base} ({n}).md"))
        };
        match fs::hard_link(&temp, &candidate) {
            Ok(()) => Some(Ok(Written {
                path: candidate,
                renamed: n > 1,
            })),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => None,
            Err(err) => Some(Err(ExportError::Write(err))),
        }
    });
    let _ = fs::remove_file(&temp);
    if let Ok(parent) = fs::File::open(dir) {
        let _ = parent.sync_all();
    }
    outcome.unwrap_or(Err(ExportError::NoFreeName))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_never_escape_the_directory() {
        assert_eq!(safe_name("../../etc/passwd"), "etc-passwd");
        assert_eq!(
            safe_name("Point PDF / budget: 2027"),
            "Point PDF - budget- 2027"
        );
        assert_eq!(safe_name(".."), "note");
        assert_eq!(safe_name("  \n\t "), "note");
        assert_eq!(safe_name(".cache"), "cache");
        assert_eq!(safe_name(&"é".repeat(200)).chars().count(), MAX_NAME_CHARS);
    }
}
