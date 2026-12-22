//! C18 · Entrées abîmées au hasard et coupures pendant une mise à jour de la base.
//! Tirages reproductibles : un échec affiche la graine et l'entrée. Données fictives.
mod common;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use zveno::storage::{SCHEMA_VERSION, Store};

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

const NOTES: usize = 4000;

/// Base écrite par la première version, assez remplie pour que la mise à jour dure.
fn first_version(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut conn = rusqlite::Connection::open(dir.join("carnet.sqlite3")).unwrap();
    conn.execute_batch(include_str!("../src/storage/migrations/001_notes.sql"))
        .unwrap();
    conn.execute_batch("PRAGMA user_version = 1").unwrap();
    let tx = conn.transaction().unwrap();
    for i in 0..NOTES {
        tx.execute_batch(&format!(
            "INSERT INTO sessions VALUES ('s{i}', 1797529200000, 1797529300000);
             INSERT INTO notes VALUES ('n{i}', 's{i}', 1797529200000, 60, 'Europe/Paris');
             INSERT INTO revisions VALUES ('n{i}', 1, NULL, 'moi', 'c{i}', 'Note {i}', NULL);
             INSERT INTO blocks VALUES ('n{i}', 1, 0, 'b1', 'Texte fictif {i} {}', 'private');",
            "mot ".repeat(60)
        ))
        .unwrap();
    }
    tx.commit().unwrap();
}

fn copy(from: &Path, to: &Path) {
    let _ = std::fs::remove_dir_all(to);
    std::fs::create_dir_all(to).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(to, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::copy(from.join("carnet.sqlite3"), to.join("carnet.sqlite3")).unwrap();
}

/// Joue Zveno dans un processus à part, tué par le test suivant.
#[test]
fn enfant_mise_a_jour() {
    if let Some(dir) = std::env::var_os("ZVENO_MISE_A_JOUR") {
        Store::open(Path::new(&dir)).unwrap();
    }
}

fn child(dir: &Path) -> std::process::Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "enfant_mise_a_jour"])
        .env("ZVENO_MISE_A_JOUR", dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn mise_a_jour_tuee_a_tout_instant_sans_perte() {
    let model: PathBuf = common::scratch("pannes", "modele");
    first_version(&model);
    let dir = common::scratch("pannes", "coupure");
    copy(&model, &dir);
    let start = Instant::now();
    assert!(child(&dir).wait().unwrap().success());
    let whole = start.elapsed();

    const CUTS: u32 = 40;
    let mut seen = std::collections::BTreeMap::new();
    for cut in 0..CUTS {
        copy(&model, &dir);
        let mut process = child(&dir);
        std::thread::sleep(whole * cut / CUTS);
        let _ = process.kill();
        process.wait().unwrap();

        // Lue telle que la coupure l'a laissée : une version entière, jamais un entre-deux.
        let conn = rusqlite::Connection::open(dir.join("carnet.sqlite3")).unwrap();
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        let check: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(check, "ok");
        drop(conn);
        *seen.entry(version).or_insert(0) += 1;

        let (store, book) = Store::open(&dir).unwrap();
        assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(book.notes().count(), NOTES);
        for (id, revision) in book.notes().step_by(397) {
            let i = id.as_str().trim_start_matches('n');
            let text = &revision.content().blocks[0].text;
            assert!(text.starts_with(&format!("Texte fictif {i} mot")), "{text}");
        }
    }
    println!("mise à jour complète {whole:?} · versions laissées par les coupures {seen:?}");
    assert!(
        seen.len() > 2,
        "les coupures doivent tomber pendant la mise à jour : {seen:?}"
    );
}
