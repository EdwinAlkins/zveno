//! Archive ZIP minimale en écriture (deflate), pour l'export du diagnostic. Pas de dépendance :
//! `miniz_oxide` compresse déjà. La lecture d'un export d'agenda est dans `agenda_file`.

use crate::agenda_file::crc32;

/// Quelques fichiers d'un total très inférieur à 4 Gio, noms ASCII sans dossier.
pub(crate) fn pack(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    let now = jiff::Zoned::now();
    let time = (now.hour() as u16) << 11 | (now.minute() as u16) << 5 | (now.second() as u16 / 2);
    let date = (now.year() as u16 - 1980) << 9 | (now.month() as u16) << 5 | now.day() as u16;
    for (name, data) in entries {
        let packed = miniz_oxide::deflate::compress_to_vec(data, 6);
        let offset = out.len() as u32;
        // Champs communs aux deux en-têtes, de la version requise à la longueur du nom.
        let mut common = Vec::new();
        for v in [20u16, 0, 8, time, date] {
            common.extend(v.to_le_bytes());
        }
        for v in [crc32(data), packed.len() as u32, data.len() as u32] {
            common.extend(v.to_le_bytes());
        }
        common.extend((name.len() as u16).to_le_bytes());
        common.extend([0; 2]); // champ supplémentaire
        out.extend(b"PK\x03\x04");
        out.extend(&common);
        out.extend(name.as_bytes());
        out.extend(packed);
        central.extend(b"PK\x01\x02");
        central.extend((3u16 << 8 | 20).to_le_bytes()); // créé sous Unix
        central.extend(&common);
        central.extend([0; 6]); // commentaire, disque, attributs internes
        central.extend((0o100_600u32 << 16).to_le_bytes());
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let start = out.len() as u32;
    out.extend(&central);
    out.extend(b"PK\x05\x06\0\0\0\0");
    for _ in 0..2 {
        out.extend((entries.len() as u16).to_le_bytes());
    }
    out.extend((central.len() as u32).to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend([0; 2]);
    out
}
