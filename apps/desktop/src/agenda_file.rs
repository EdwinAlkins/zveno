//! B02 · Agenda importé depuis un export Google (Paramètres → Importer et exporter → Exporter).
//!
//! Solution de repli quand l'organisation désactive l'adresse secrète iCal. L'export est une
//! archive `.zip` contenant un `.ics` par agenda ; un `.ics` seul est aussi accepté. Les agendas
//! sont réunis dans une copie privée (`agenda.ics`, mode 600) du dossier de données, relue comme
//! le lien. Rien n'est mis à jour tout seul : réimporter remplace la copie.
use carnet_core::t;
use std::io::Write as _;
use std::path::{Path, PathBuf};

use crate::agenda::AgendaError;

/// Taille maximale d'un export, archive ou agendas décompressés.
const MAX_BYTES: usize = 64 * 1024 * 1024;
/// Un export Google contient un fichier par agenda. Au-delà, l'archive n'en est pas un.
const MAX_FILES: usize = 1_000;
/// Nom de la copie dans le dossier de données.
pub const FILE_NAME: &str = "agenda.ics";

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE_NAME)
}

fn le16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn le32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| {
            (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())
        })
    })
}

/// Fichiers `.ics` d'une archive zip (stockés ou compressés en deflate), dans l'ordre.
fn unzip_ics(zip: &[u8]) -> Option<Vec<Vec<u8>>> {
    // Fin du répertoire central : 22 octets plus un commentaire d'au plus 64 Kio.
    let floor = zip.len().saturating_sub(22 + 65_535);
    let end = (floor..=zip.len().checked_sub(22)?)
        .rev()
        .find(|&i| zip[i..].starts_with(&[0x50, 0x4b, 0x05, 0x06]))?;
    let count = le16(zip, end + 10).filter(|&n| n <= MAX_FILES)?;
    let mut at = le32(zip, end + 16)?;
    let (mut out, mut total) = (Vec::new(), 0usize);
    for _ in 0..count {
        if !zip.get(at..)?.starts_with(&[0x50, 0x4b, 0x01, 0x02]) {
            return None;
        }
        let method = le16(zip, at + 10)?;
        let packed = le32(zip, at + 20)?;
        let size = le32(zip, at + 24)?;
        let (name_len, extra, comment) = (
            le16(zip, at + 28)?,
            le16(zip, at + 30)?,
            le16(zip, at + 32)?,
        );
        let local = le32(zip, at + 42)?;
        let name = zip.get(at + 46..at + 46 + name_len)?;
        let crc = le32(zip, at + 16)?;
        at += 46 + name_len + extra + comment;
        if !name.to_ascii_lowercase().ends_with(b".ics") {
            continue;
        }
        total = total.checked_add(size)?;
        if total > MAX_BYTES || !zip.get(local..)?.starts_with(&[0x50, 0x4b, 0x03, 0x04]) {
            return None;
        }
        let start = local + 30 + le16(zip, local + 26)? + le16(zip, local + 28)?;
        let data = zip.get(start..start.checked_add(packed)?)?;
        let text = match method {
            // La taille annoncée compte dans le total : une autre taille le contournerait.
            0 if packed == size => data.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, size).ok()?,
            _ => return None,
        };
        if text.len() != size || crc32(&text) as usize != crc {
            return None;
        }
        out.push(text);
    }
    Some(out)
}

/// Agendas d'un export : archive zip ou `.ics` seul, mis bout à bout.
pub fn calendars(bytes: &[u8]) -> Result<String, AgendaError> {
    let parts = if bytes.starts_with(b"PK") {
        unzip_ics(bytes).ok_or(AgendaError::Format)?
    } else {
        vec![bytes.to_vec()]
    };
    let mut text = String::new();
    for part in parts {
        let part = String::from_utf8(part).map_err(|_| AgendaError::Format)?;
        let part = part.trim_start_matches('\u{feff}').trim();
        if !part.starts_with("BEGIN:VCALENDAR") {
            return Err(AgendaError::Format);
        }
        text.push_str(part);
        text.push_str("\r\n");
    }
    if text.is_empty() {
        return Err(AgendaError::Format);
    }
    Ok(text)
}

/// Lit la copie privée.
pub fn read(path: &Path) -> Result<String, AgendaError> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| AgendaError::Fetch)?;
    if bytes.len() > MAX_BYTES {
        return Err(AgendaError::Format);
    }
    String::from_utf8(bytes).map_err(|_| AgendaError::Format)
}

/// Date de la copie, pour signaler un import ancien.
pub fn imported_utc_ms(path: &Path) -> Option<i64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(
        modified
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis() as i64,
    )
}

/// Bilan d'un import : réunions des 36 prochaines heures, réunions passées conservées.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Imported {
    pub soon: usize,
    pub kept: usize,
}

/// Importe un export : vérifie qu'il se décode, puis remplace la copie privée d'un seul coup.
/// Un export Google peut être borné : les réunions antérieures à son début sont reprises de la
/// copie en place.
pub fn import(from: &Path, data_dir: &Path, now_ms: i64) -> Result<Imported, String> {
    use std::io::Read as _;
    let mut bytes = Vec::new();
    std::fs::File::open(from)
        .and_then(|f| f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes))
        .map_err(|_| t!("Fichier illisible.", "The file cannot be read.").to_owned())?;
    if bytes.len() > MAX_BYTES {
        return Err(t!(
            "Fichier trop volumineux (64 Mio au plus).",
            "File too large (64 MiB at most)."
        )
        .into());
    }
    let mut text = calendars(&bytes).map_err(|_| {
        t!(
            "Ce fichier n'est pas un export d'agenda (.zip ou .ics).",
            "This file is not a calendar export (.zip or .ics)."
        )
        .to_owned()
    })?;
    let found = crate::agenda::upcoming(&text, now_ms, now_ms + 36 * 3_600_000).map_err(|_| {
        t!(
            "Ce fichier n'est pas un export d'agenda (.zip ou .ics).",
            "This file is not a calendar export (.zip or .ics)."
        )
        .to_owned()
    })?;
    let target = path(data_dir);
    let mut kept = 0;
    if target.exists() {
        let past = read(&target)
            .and_then(|old| {
                crate::agenda::past_only_in(&old, &text, now_ms, &jiff::tz::TimeZone::system())
            })
            .map_err(|_| {
                t!("L'agenda déjà importé est illisible. Retirez-le avant d'importer celui-ci.", "The calendar already imported cannot be read. Remove it before importing this one.")
                    .to_owned()
            })?;
        if past.1 > 0 {
            text.push_str(&past.0);
            kept = past.1;
        }
        if text.len() > MAX_BYTES {
            return Err(t!(
                "Agenda et réunions passées trop volumineux (64 Mio au plus).",
                "Calendar and past meetings are too large (64 MiB at most)."
            )
            .into());
        }
    }
    let temp = data_dir.join(format!(".{FILE_NAME}.tmp"));
    let written = (|| {
        use std::os::unix::fs::OpenOptionsExt as _;
        // Un reste d'import interrompu est retiré, jamais suivi s'il s'agit d'un lien.
        match std::fs::remove_file(&temp) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
        return Err(t!(
            "Copie de l'agenda impossible dans le dossier de Zveno.",
            "Could not copy the calendar into the Zveno folder."
        )
        .into());
    }
    Ok(Imported {
        soon: found.len(),
        kept,
    })
}

/// Retire la copie privée.
pub fn remove(data_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path(data_dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Sélecteur de fichiers du bureau pour un export d'agenda. `Ok(None)` si la personne annule.
pub fn pick() -> Result<Option<PathBuf>, String> {
    crate::portal::pick_file(
        t!("Importer un export d'agenda", "Import a calendar export"),
        t!(
            "Export d'agenda (.zip, .ics)",
            "Calendar export (.zip, .ics)"
        ),
        &["*.zip", "*.ics"],
        &["text/calendar", "application/zip"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Point fictif\r\nDTSTART:20261221T130000Z\r\nDTEND:20261221T133000Z\r\nATTENDEE:mailto:a@exemple.test\r\nATTENDEE:mailto:b@exemple.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    const ICS2: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:b\r\nSUMMARY:Revue fictive\r\nDTSTART:20261221T150000Z\r\nDTEND:20261221T153000Z\r\nATTENDEE:mailto:a@exemple.test\r\nATTENDEE:mailto:b@exemple.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    /// Archive minimale : une entrée deflate, une stockée, un fichier ignoré.
    fn zip(entries: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let (mut out, mut central) = (Vec::new(), Vec::new());
        for (name, data, deflate) in entries {
            let packed = if *deflate {
                miniz_oxide::deflate::compress_to_vec(data, 6)
            } else {
                data.to_vec()
            };
            let method: u16 = if *deflate { 8 } else { 0 };
            let offset = out.len() as u32;
            let header = |sig: &[u8], central: bool| {
                let mut h = sig.to_vec();
                if central {
                    h.extend(20u16.to_le_bytes());
                }
                h.extend(20u16.to_le_bytes());
                h.extend(0u16.to_le_bytes());
                h.extend(method.to_le_bytes());
                h.extend([0u8; 4]); // heure, date
                h.extend(crc32(data).to_le_bytes());
                h.extend((packed.len() as u32).to_le_bytes());
                h.extend((data.len() as u32).to_le_bytes());
                h.extend((name.len() as u16).to_le_bytes());
                h.extend(0u16.to_le_bytes());
                if central {
                    h.extend([0u8; 6]); // commentaire, disque, attributs internes
                    h.extend(0u32.to_le_bytes()); // attributs externes
                    h.extend(offset.to_le_bytes());
                }
                h.extend(name.as_bytes());
                h
            };
            out.extend(header(&[0x50, 0x4b, 0x03, 0x04], false));
            out.extend(&packed);
            central.extend(header(&[0x50, 0x4b, 0x01, 0x02], true));
        }
        let start = out.len() as u32;
        out.extend(&central);
        out.extend([0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((entries.len() as u16).to_le_bytes());
        out.extend((central.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend(0u16.to_le_bytes());
        out
    }

    #[test]
    fn export_zip_reunit_les_agendas() {
        let archive = zip(&[
            ("perso@exemple.test.ics", ICS.as_bytes(), true),
            ("lisez-moi.txt", b"rien", false),
            (
                "Rotation_c_123@group.calendar.google.com.ics",
                ICS2.as_bytes(),
                false,
            ),
        ]);
        let text = calendars(&archive).unwrap();
        let from = jiff::Timestamp::from_second(1_797_840_000).unwrap(); // 21/12/2026 8 h UTC
        let ms = from.as_millisecond();
        let found = crate::agenda::upcoming(&text, ms, ms + 36 * 3_600_000).unwrap();
        let titles: Vec<_> = found.iter().map(|m| m.title.as_str()).collect();
        assert_eq!(titles, ["Point fictif", "Revue fictive"]);
    }

    #[test]
    fn ics_seul_accepte_le_reste_refuse() {
        assert!(calendars(ICS.as_bytes()).is_ok());
        assert_eq!(calendars(b"<html>"), Err(AgendaError::Format));
        assert_eq!(calendars(b"PK\x03\x04tronque"), Err(AgendaError::Format));
        assert_eq!(
            calendars(&zip(&[("a.txt", b"x", false)])),
            Err(AgendaError::Format)
        );
    }

    #[test]
    fn import_remplace_la_copie_privee() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("carnet-b02-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let export = dir.join("export avec espace.ical.zip");
        std::fs::write(&export, zip(&[("p.ics", ICS.as_bytes(), true)])).unwrap();
        let now = jiff::Timestamp::from_second(1_797_840_000)
            .unwrap()
            .as_millisecond();
        let done = |soon, kept| Ok(Imported { soon, kept });
        assert_eq!(import(&export, &dir, now), done(1, 0));
        // Un export qui commence plus tard garde la réunion passée, sans la doubler ensuite.
        std::fs::write(&export, zip(&[("p.ics", ICS2.as_bytes(), true)])).unwrap();
        assert_eq!(import(&export, &dir, now), done(1, 1));
        assert_eq!(import(&export, &dir, now), done(1, 1));
        let both = read(&path(&dir)).unwrap();
        assert_eq!(both.matches("Point fictif").count(), 1);
        assert_eq!(both.matches("Revue fictive").count(), 1);
        let copy = path(&dir);
        assert_eq!(
            std::fs::metadata(&copy).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(read(&copy).unwrap().contains("Point fictif"));
        // Un mauvais fichier ne touche pas la copie en place.
        std::fs::write(&export, b"pas un agenda").unwrap();
        assert!(import(&export, &dir, now).is_err());
        assert!(read(&copy).unwrap().contains("Point fictif"));
        remove(&dir).unwrap();
        assert!(!copy.exists());
        remove(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Le total ne compte que la taille annoncée : elle doit être la vraie.
    #[test]
    fn archives_incoherentes_refusees_sans_les_decompresser() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let good = zip(&[("a.ics", ICS.as_bytes(), false)]);
        assert!(calendars(&good).is_ok());
        let central = good.len() - 22 - (46 + 5);
        let patched = |at: usize, value: u32| {
            let mut bad = good.clone();
            bad[at..at + 4].copy_from_slice(&value.to_le_bytes());
            bad
        };
        // Entrée stockée annoncée vide : répétée, elle remplissait la mémoire.
        assert!(calendars(&patched(central + 24, 0)).is_err());
        assert!(
            calendars(&patched(central + 16, 1)).is_err(),
            "contenu altéré"
        );
        assert!(calendars(&patched(central + 42, u32::MAX)).is_err());
        assert!(calendars(&patched(central + 20, u32::MAX)).is_err());
        let mut many = good.clone();
        let end = many.len() - 22;
        many[end + 10..end + 12].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(calendars(&many).is_err());
        // Bombe : 80 Mio de zéros annoncés petits, ou annoncés tels quels.
        let bomb = zip(&[("b.ics", &vec![0; 80 << 20], true)]);
        assert!(bomb.len() < 200_000 && calendars(&bomb).is_err());
        let mut lying = bomb.clone();
        let size = lying.len() - 22 - (46 + 5) + 24;
        lying[size..size + 4].copy_from_slice(&100u32.to_le_bytes());
        assert!(calendars(&lying).is_err());
        // Tronquée à n'importe quel octet : un refus, jamais une panique.
        for n in 0..good.len() {
            assert!(calendars(&good[..n]).is_err());
        }
    }

    #[test]
    fn copie_d_agenda_sans_suivre_un_lien() {
        let dir = std::env::temp_dir().join(format!("zveno-c15-ics-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (source, other) = (dir.join("export.ics"), dir.join("autre.txt"));
        std::fs::write(&source, ICS).unwrap();
        std::fs::write(&other, "intact").unwrap();
        std::os::unix::fs::symlink(&other, dir.join(format!(".{FILE_NAME}.tmp"))).unwrap();
        assert!(import(&source, &dir, 0).is_ok());
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "intact");
        assert!(read(&path(&dir)).unwrap().contains("Point fictif"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
