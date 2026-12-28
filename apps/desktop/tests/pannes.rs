//! C18 · Entrées abîmées au hasard.
//! Tirages reproductibles : un échec affiche la graine et l'entrée. Données fictives.
mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::process::Command;
use std::time::{Duration, Instant};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// Fragments qui visent les cas limites des formats lus.
const NASTY: &[&[u8]] = &[
    b"\0",
    b"\r\n",
    b"\r\n ",
    b"\xff\xfe",
    b"\"",
    b"\\",
    b";",
    b":",
    b",",
    b"=",
    b"{",
    b"[",
    b"99999999999999999999",
    b"-1",
    b"0",
    b"T",
    b"Z",
    b"\xf0\x9f\x98",
    "é".as_bytes(),
    b"BEGIN:VEVENT\r\n",
    b"END:VEVENT\r\n",
    b"FREQ=DAILY;INTERVAL=0",
    b"BYDAY=-5FR,53MO",
    b"BYSETPOS=-366",
    b"TZID=Nulle/Part",
    b"00000000T000000",
    b"99991231T235959Z",
    b"**",
    b"](",
    b"https://",
    b"<a href=",
    b"&#",
    b"PK\x01\x02",
    b"PK\x05\x06",
    b"\xff\xff\xff\xff",
    b"[1]",
];

fn damage(random: &mut Random, source: &[u8]) -> Vec<u8> {
    let mut data = source.to_vec();
    for _ in 0..=random.below(6) {
        let at = random.below(data.len() + 1);
        let end = (at + random.below(24)).min(data.len());
        match random.below(6) {
            0 if at < data.len() => data[at] = random.next() as u8,
            1 => {
                data.drain(at..end);
            }
            2 => {
                let part = data[at..end].to_vec();
                data.splice(at..at, part);
            }
            3 => data.truncate(at),
            4 if at < data.len() => data[at] ^= 1 << random.below(8),
            _ => {
                let piece = NASTY[random.below(NASTY.len())];
                data.splice(at..at, piece.iter().copied());
            }
        }
    }
    data
}

fn torture(name: &str, sources: &[&[u8]], count: usize, run: impl Fn(&[u8])) {
    let mut slowest = Duration::ZERO;
    for seed in 1..=count as u64 {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let source = sources[random.below(sources.len())];
        let data = damage(&mut random, source);
        let start = Instant::now();
        let done = catch_unwind(AssertUnwindSafe(|| run(&data)));
        let took = start.elapsed();
        slowest = slowest.max(took);
        assert!(
            done.is_ok() && took < Duration::from_secs(2),
            "{name} · graine {seed} · {took:?}\n{}",
            String::from_utf8_lossy(&data)
        );
    }
    println!("{name} · {count} entrées abîmées · la plus lente {slowest:?}");
}

const ICS: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nSUMMARY:Point\\, fictif\r\nDTSTART;TZID=Europe/Paris:20261201T130000\r\nDTEND;TZID=Europe/Paris:20261201T133000\r\nRRULE:FREQ=MONTHLY;BYDAY=1TU,-1FR;BYSETPOS=-1;UNTIL=20271231T000000Z\r\nEXDATE;TZID=Europe/Paris:20270105T130000\r\nATTENDEE;CN=\"Alice; Fictive\":mailto:a@exemple.test\r\nX-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r\nDESCRIPTION:Ordre <b>du</b> jour\\n<a href=\"https://exemple.test/x\">lien</a>\r\n long\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:b\r\nDTSTART;VALUE=DATE:20240229\r\nRRULE:FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=29,-1;COUNT=9\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:c\r\nDTSTART:20261221T080000Z\r\nDURATION:PT30M\r\nRRULE:FREQ=WEEKLY;INTERVAL=2;WKST=SU;BYDAY=MO,WE\r\nATTENDEE:mailto:b@exemple.test\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

#[test]
fn agenda_abime_sans_plantage_ni_blocage() {
    const NOW: i64 = 1_798_000_000_000;
    const YEAR: i64 = 366 * 86_400_000;
    torture("agenda", &[ICS.as_bytes()], 6000, |data| {
        let text = String::from_utf8_lossy(data);
        let _ = zveno::agenda::upcoming(&text, NOW - 2 * YEAR, NOW + YEAR);
        let _ = zveno::agenda::clean_description(&text);
        let _ = zveno::agenda::links_in(&text);
    });
}

/// Archive écrite par Python, comme un vrai export, puis abîmée.
#[test]
fn archive_abimee_sans_plantage_ni_memoire_sans_borne() {
    let dir = common::scratch("pannes", "zip");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("export.zip");
    let script = "import sys,zipfile\nz=zipfile.ZipFile(sys.argv[1],'w',zipfile.ZIP_DEFLATED)\nz.writestr('a.ics',sys.argv[2])\nz.writestr('b.ics',sys.argv[2],zipfile.ZIP_STORED)\nz.close()";
    let made = Command::new("python3")
        .args(["-I", "-c", script])
        .arg(&path)
        .arg(ICS)
        .status()
        .unwrap();
    assert!(made.success());
    let zip = std::fs::read(&path).unwrap();
    assert!(
        zveno::agenda_file::calendars(&zip)
            .unwrap()
            .contains("Point")
    );
    torture("archive", &[&zip], 20_000, |data| {
        let _ = zveno::agenda_file::calendars(data);
    });
}

#[test]
fn reponses_d_ia_et_textes_abimes_sans_plantage() {
    use zveno::inference::{chat_reply, parse_response};
    use zveno::ui::{markup, preview};
    let items = br#"{"propositions":[{"type":"decision","texte":"Sondage retenu","preuves":[1,2]},{"type":"action","texte":"Relire","preuves":[3]}]}"#;
    let chat = br#"{"choices":[{"message":{"role":"assistant","content":"```json\n{\"reponse\":\"oui [1]\"}\n```"}}],"usage":{"total_tokens":123}}"#;
    torture("réponse d'IA", &[items, chat], 20_000, |data| {
        let _ = parse_response(data);
        let _ = chat_reply(data);
    });
    let note = "# Titre\n\n- **gras** et `code` ![x](https://e.test/a.png) [lien](https://e.test)\n\n> cité 😀\n\n| a | b |\n|---|---|\n| 1 | 2 |\n";
    torture("texte de note", &[note.as_bytes()], 20_000, |data| {
        let text = String::from_utf8_lossy(data);
        for line in preview::lines(&text) {
            std::hint::black_box(&line);
        }
        let _ = preview::inline(&text);
        let _ = preview::spans(&text);
        let _ = preview::emphasis(&text);
        let chars = text.chars().count();
        let _ = markup::toggle_bold(&text, chars / 3, chars / 2);
        let _ = markup::toggle_bold(&text, chars, 0);
    });
}
