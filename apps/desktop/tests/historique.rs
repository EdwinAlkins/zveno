//! C14 · Coût de l'historique : 1 000 séances fictives, mesure lancée à la main.
//! `cargo test --release -p zveno --test historique -- --ignored --nocapture`

mod common;

use std::time::Instant;

use carnet_core::{
    AuthorId, Change, Command, CommandId, NoteId, RevisionNumber, SegmentId, SessionId,
};
use zveno::storage::{ChangePassage, Filter, Store, create_backup};

const SESSIONS: usize = 1_000;
const REVISIONS: usize = 40;
const SEGMENTS: usize = 200;
const BYTES: usize = 5_000;

/// (mémoire résidente, pic) en Mio.
fn memory() -> (u64, u64) {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let field = |name: &str| {
        let line = status.lines().find(|l| l.starts_with(name)).unwrap();
        let kib: u64 = line.split_whitespace().nth(1).unwrap().parse().unwrap();
        kib / 1024
    };
    (field("VmRSS:"), field("VmHWM:"))
}

fn reset_peak() {
    let _ = std::fs::write("/proc/self/clear_refs", "5");
}

fn fill(dir: &std::path::Path) {
    let mut db = rusqlite::Connection::open(dir.join("carnet.sqlite3")).unwrap();
    db.execute_batch("PRAGMA synchronous=OFF").unwrap();
    let tx = db.transaction().unwrap();
    let words = [
        "budget",
        "programme",
        "planning",
        "migration",
        "relance",
        "export",
    ];
    for s in 0..SESSIONS {
        let (session, note) = (format!("s{s}"), format!("n{s}"));
        tx.execute(
            "INSERT INTO sessions (id,started_utc_ms) VALUES (?1,?2)",
            rusqlite::params![session, s as i64 * 3_600_000],
        )
        .unwrap();
        tx.execute("INSERT INTO notes (id,session,created_utc_ms,offset_minutes,zone) VALUES (?1,?2,?3,60,'Europe/Paris')", rusqlite::params![note, session, s as i64 * 3_600_000]).unwrap();
        for r in 1..=REVISIONS {
            let command = format!("c{s}-{r}");
            let parent = (r > 1).then(|| r as i64 - 1);
            tx.execute("INSERT INTO revisions (note,number,parent,author,command,title,project) VALUES (?1,?2,?3,'moi',?4,?5,NULL)", rusqlite::params![note, r as i64, parent, command, format!("Réunion {s}")]).unwrap();
            let mut text = format!("séance{s} révision{r} ");
            let mut i = s + r;
            while text.len() < BYTES {
                text.push_str(words[i % words.len()]);
                text.push(' ');
                i += 1 + i % 5;
            }
            tx.execute("INSERT INTO blocks (note,revision,position,id,text,visibility) VALUES (?1,?2,0,'texte',?3,'private')", rusqlite::params![note, r as i64, text]).unwrap();
        }
    }
    for s in 0..SESSIONS {
        for n in 0..SEGMENTS {
            let text = format!(
                "Passage fictif {n} de la séance {s} sur le {}",
                words[(s + n) % words.len()]
            );
            tx.execute("INSERT INTO segments (session,id,revision,track,start_ms,stability,text) VALUES (?1,?2,1,'micro',?3,'final',?4)", rusqlite::params![format!("s{s}"), format!("p{n}"), n as i64 * 5_000, text]).unwrap();
        }
    }
    // Même contenu que l'application : dernière révision de chaque note, puis passages.
    tx.execute_batch("
        INSERT INTO search (title,body,kind,ref,session,project,utc_ms,revision)
        SELECT r.title,b.text,'note',n.id,n.session,'',n.created_utc_ms,r.number
        FROM notes n JOIN revisions r ON r.note=n.id JOIN blocks b ON b.note=n.id AND b.revision=r.number
        WHERE r.number=(SELECT max(number) FROM revisions WHERE note=n.id);
        INSERT INTO search (title,body,kind,ref,session,project,utc_ms,revision)
        SELECT '',s.text,'segment',s.id,s.session,'',s.start_ms,1 FROM segments s;
        INSERT INTO search_segments SELECT session,ref,rowid FROM search WHERE kind='segment';").unwrap();
    tx.commit().unwrap();
}

#[test]
#[ignore = "mesure, environ une minute"]
fn cout_de_mille_seances() {
    let dir = common::scratch("c14", "mille");
    drop(Store::open(&dir).unwrap());
    fill(&dir);
    drop(Store::open(&dir).unwrap());
    let size = std::fs::metadata(dir.join("carnet.sqlite3")).unwrap().len() >> 20;
    println!("base {size} Mio, {SESSIONS} séances de {REVISIONS} révisions de {BYTES} octets");
    // La mémoire de la préparation est rendue par l'allocateur au mieux : mesurer un écart.
    let mut times = Vec::new();
    for _ in 0..5 {
        let start = Instant::now();
        drop(Store::open(&dir).unwrap());
        times.push(start.elapsed());
    }
    times.sort();
    // SAFETY: rend au système les pages libres, sans autre effet.
    unsafe { libc::malloc_trim(0) };
    let before = memory().0;
    reset_peak();
    let (mut store, mut book) = Store::open(&dir).unwrap();
    let (rss, peak) = memory();
    println!(
        "ouverture médiane {:?}, mémoire +{} Mio, pic +{} Mio",
        times[2],
        rss.saturating_sub(before),
        peak.saturating_sub(before)
    );
    let start = Instant::now();
    let old = book
        .revision(&NoteId::new("n500").unwrap(), RevisionNumber::FIRST)
        .unwrap();
    assert!(
        old.content().blocks[0]
            .text
            .starts_with("séance500 révision1 ")
    );
    println!("première révision d'une note {:?}", start.elapsed());
    for query in ["séance742", "budget"] {
        let start = Instant::now();
        let hits = store.search(query, &Filter::default(), 50).unwrap();
        println!(
            "recherche {query} {:?}, {} résultats",
            start.elapsed(),
            hits.len()
        );
    }
    let mut times = Vec::new();
    for i in 0..20 {
        let note = NoteId::new("n500").unwrap();
        let command = Command::Edit {
            id: CommandId::new(format!("mesure-{i}")).unwrap(),
            session: SessionId::new("s500").unwrap(),
            parent: book.current(&note).unwrap().number(),
            author: AuthorId::new("moi").unwrap(),
            content: book.current(&note).unwrap().content().clone(),
            note,
        };
        let start = Instant::now();
        let Change::New(pending) = book.prepare(command).unwrap() else {
            panic!("rejeu inattendu");
        };
        store.write(&pending).unwrap();
        book.confirm(pending).unwrap();
        times.push(start.elapsed());
    }
    times.sort();
    println!(
        "sauvegarde d'une note, médiane {:?}, maximum {:?}",
        times[10], times[19]
    );
    let mut times = Vec::new();
    for i in 0..20 {
        let change = ChangePassage {
            session: SessionId::new("s500").unwrap(),
            id: SegmentId::new(format!("p{i}")).unwrap(),
            expected: RevisionNumber::FIRST,
            text: Some(format!("Correction fictive {i}")),
        };
        let start = Instant::now();
        store.change_passage(&change).unwrap();
        times.push(start.elapsed());
    }
    times.sort();
    println!(
        "correction d'un passage, médiane {:?}, maximum {:?}",
        times[10], times[19]
    );
    let start = Instant::now();
    let before = memory().0;
    reset_peak();
    let copy = dir.join("copies").join("c.sqlite3");
    create_backup(&dir, &copy).unwrap();
    println!(
        "copie et empreinte {:?}, pic +{} Mio",
        start.elapsed(),
        memory().1.saturating_sub(before)
    );
    // Un demi-gigaoctet de données fictives.
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
