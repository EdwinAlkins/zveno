//! Heure du système et dossiers habituels de la personne (XDG).
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// Heure du système en millisecondes UTC. Zéro si l'horloge est réglée avant 1970.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Même horloge en nanosecondes, pour des identifiants propres à un lancement.
pub(crate) fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

/// Dossier donné par `variable` s'il est absolu (la norme XDG ignore les autres), sinon
/// `fallback` sous le dossier personnel.
pub(crate) fn xdg_dir(variable: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(fallback)))
}
