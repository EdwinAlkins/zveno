//! Seul un délai validé franchit la frontière HTTP. Aucun renvoi automatique.
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn seconds(input: &str, now: SystemTime) -> Option<u64> {
    let s = input.trim();
    if s.bytes().all(|b| b.is_ascii_digit()) {
        return s.parse().ok();
    }
    // IMF-fixdate. Reconvertir en date civile pour contrôler les jours impossibles.
    if !s.is_ascii()
        || s.len() != 29
        || &s[3..5] != ", "
        || &s[7..8] != " "
        || &s[11..12] != " "
        || &s[16..17] != " "
        || &s[19..20] != ":"
        || &s[22..23] != ":"
        || &s[25..] != " GMT"
    {
        return None;
    }
    let month = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|&m| m == &s[8..11])? as i64
        + 1;
    let year = s[12..16].parse::<i64>().ok()?;
    let day = s[5..7].parse::<u32>().ok()?;
    let h = s[17..19].parse::<u64>().ok()?;
    let m = s[20..22].parse::<u64>().ok()?;
    let sec = s[23..25].parse::<u64>().ok()?;
    if h > 23 || m > 59 || sec > 59 || year < 1970 {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let march = if month <= 2 { month + 9 } else { month - 3 };
    let days =
        365 * y + y / 4 - y / 100 + y / 400 + (153 * march + 2) / 5 + i64::from(day) - 719469;
    if carnet_core::export::civil(days) != (year, month as u32, day)
        || ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize] != &s[..3]
    {
        return None;
    }
    let at = days as u64 * 86400 + h * 3600 + m * 60 + sec;
    Some(at.saturating_sub(now.duration_since(UNIX_EPOCH).ok()?.as_secs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delai_ou_date_http_sans_reprendre_le_texte() {
        let now = UNIX_EPOCH + std::time::Duration::from_secs(86400);
        for (value, expected) in [
            ("42", Some(42)),
            ("Fri, 02 Jan 1970 00:01:02 GMT", Some(62)),
            ("Thu, 01 Jan 1970 00:01:02 GMT", Some(0)),
            ("Fri, 31 Feb 2024 00:01:02 GMT", None),
            ("texte privé", None),
            ("-10", None),
        ] {
            assert_eq!(seconds(value, now), expected);
        }
    }
}
