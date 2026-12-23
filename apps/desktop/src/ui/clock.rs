//! Heure locale de la note : décalage et nom du fuseau, pour dater et classer (N04).
use carnet_core::t;

use carnet_core::NoteDate;
use carnet_core::export::civil;

/// Décalage local en minutes à cet instant, selon la base de fuseaux du système.
pub fn local_offset_minutes(utc_ms: i64) -> i16 {
    let seconds = utc_ms.div_euclid(1000) as libc::time_t;
    // SAFETY: `libc::tm` est une structure C d'entiers et d'un pointeur, pour laquelle des
    // octets nuls forment une valeur valide (pointeur nul), aussitôt remplie par l'appel.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `seconds` et `tm` sont des valeurs locales valides pendant l'appel. `localtime_r`
    // est la variante réentrante : elle n'écrit que dans `tm` et ne garde aucun pointeur.
    let result = unsafe { libc::localtime_r(&seconds, &mut tm) };
    if result.is_null() {
        return 0;
    }
    let minutes = tm.tm_gmtoff / 60;
    minutes.clamp(-18 * 60, 18 * 60) as i16
}

/// Nom IANA du fuseau : variable `TZ`, puis cible de `/etc/localtime`, sinon `UTC`.
pub fn local_zone() -> String {
    if let Ok(tz) = std::env::var("TZ") {
        let tz = tz.trim_start_matches(':');
        if !tz.is_empty() && !tz.starts_with('/') {
            return tz.to_owned();
        }
    }
    std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| {
            let s = p.to_string_lossy().into_owned();
            s.split_once("zoneinfo/").map(|(_, zone)| zone.to_owned())
        })
        .filter(|zone| !zone.is_empty())
        .unwrap_or_else(|| "UTC".to_owned())
}

/// Date de la note à cet instant, à l'heure locale.
pub fn local_date(utc_ms: i64) -> NoteDate {
    NoteDate::new(utc_ms, local_offset_minutes(utc_ms), local_zone())
        .or_else(|_| NoteDate::new(utc_ms, 0, "UTC"))
        .expect("date UTC toujours valide")
}

/// Jour local `AAAA-MM-JJ` d'un instant, avec le décalage enregistré dans la note.
pub fn local_day(utc_ms: i64, offset_minutes: i16) -> String {
    let local = utc_ms.div_euclid(60_000) + i64::from(offset_minutes);
    let (y, m, d) = civil(local.div_euclid(1440));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Heure locale `HH:MM` d'un instant, avec le décalage enregistré dans la note.
pub(super) fn local_time(utc_ms: i64, offset_minutes: i16) -> String {
    let minutes = (utc_ms.div_euclid(60_000) + i64::from(offset_minutes)).rem_euclid(1440);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

/// Mois de 1 à 12, en toutes lettres.
pub(super) fn month(month: usize) -> &'static str {
    t!(
        [
            "janvier",
            "février",
            "mars",
            "avril",
            "mai",
            "juin",
            "juillet",
            "août",
            "septembre",
            "octobre",
            "novembre",
            "décembre",
        ],
        [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ]
    )[month.clamp(1, 12) - 1]
}

/// Jour de la semaine, lundi valant 0.
pub(super) fn day(day: usize) -> &'static str {
    t!(
        [
            "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"
        ],
        [
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
            "Sunday"
        ]
    )[day]
}

pub(super) fn short_day(day: usize) -> &'static str {
    t!(
        ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."],
        ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    )[day]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_change_follows_the_note_offset() {
        // 22:30 UTC le 17 = 23:30 à Paris, encore le 17 ; 23:30 UTC = 00:30 le 18.
        assert_eq!(local_day(1_797_546_600_000, 60), "2026-12-17");
        assert_eq!(local_day(1_797_550_200_000, 60), "2026-12-18");
        assert_eq!(local_day(1_797_550_200_000, 0), "2026-12-17");
        // Changement d'année vers l'ouest : 31/12 21:00 à -5 h = 01/01 02:00 UTC.
        assert_eq!(local_day(1798768800000, -300), "2026-12-31");
    }

    #[test]
    fn offset_matches_the_system_date_command_in_winter_and_summer() {
        // Même base de fuseaux que `date`, sans modifier l'environnement du processus.
        for utc_ms in [1_797_546_600_000_i64, 1_783_000_000_000] {
            let out = std::process::Command::new("date")
                .args(["-d", &format!("@{}", utc_ms / 1000), "+%z"])
                .output()
                .expect("commande date");
            let z = String::from_utf8(out.stdout).unwrap();
            let z = z.trim();
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let hours: i16 = z[1..3].parse().unwrap();
            let minutes: i16 = z[3..5].parse().unwrap();
            assert_eq!(
                local_offset_minutes(utc_ms),
                sign * (hours * 60 + minutes),
                "{z}"
            );
        }
    }
}
