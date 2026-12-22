//! Carnet de démonstration en anglais, entièrement fictif, pour les captures et les vidéos.
//!
//! `cargo run --example demo -- DOSSIER`, puis `zveno --dossier DOSSIER`. Le dossier ne doit
//! pas exister : un carnet réel ne peut pas être écrasé.
use std::path::Path;

use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, Evidence, Kind, NoteDate, NoteId,
    ProjectId, Proposal, ProposalId, RevisionNumber, Segment, SegmentId, SessionId, SourceRef,
    Stability, Track, Visibility,
};
use zveno::storage::{Request, Saver, Store};

const HOUR: i64 = 3_600_000;

const LINES: [(Track, &str); 10] = [
    (
        Track::Microphone,
        "Hi everyone. Let's plan the first Zveno release.",
    ),
    (
        Track::Output,
        "The Debian package installs fine and all the tests pass.",
    ),
    (
        Track::Output,
        "We compared both models. We decided to keep Whisper.",
    ),
    (
        Track::Microphone,
        "Good. Does it still run without a graphics card?",
    ),
    (Track::Output, "Yes, it is slower but it works."),
    (
        Track::Microphone,
        "Alice will write the install guide by Friday.",
    ),
    (Track::Output, "Sure, I'll add some screenshots as well."),
    (Track::Output, "Who will test the Fedora package?"),
    (
        Track::Microphone,
        "We don't know yet. Let's settle that next week.",
    ),
    (Track::Output, "Marc will record the demo video on Monday."),
];

/// (type, texte, index du passage cité)
const ITEMS: [(&str, &str, usize); 4] = [
    ("decision", "Keep Whisper for transcription.", 2),
    ("action", "Write the install guide.", 5),
    ("action", "Record the demo video.", 9),
    ("question", "Who will test the Fedora package?", 7),
];

const NOTES: [(&str, &str, &str, i64); 4] = [
    (
        "launch",
        "Zveno release plan",
        "- Which speech model?\n- Install guide\n- Fedora package?\n",
        2,
    ),
    (
        "design",
        "Design sync",
        "## Search screen\n\n- Filters move to the left\n- Empty state needs a clearer message\n",
        26,
    ),
    (
        "one",
        "One-on-one with Sam",
        "- Wants to work more on the audio engine\n- Next check-in in two weeks\n",
        50,
    ),
    (
        "retro",
        "Team retrospective",
        "- Reviews are faster\n- Too many meetings on Thursday\n",
        74,
    ),
];

pub fn populate(dir: &Path, now_ms: i64) -> NoteId {
    let (mut store, book) = Store::open(dir).expect("base de démonstration");
    store.set_preference("langue", "en").unwrap();
    let session = |id: &str| SessionId::new(format!("demo-{id}")).unwrap();
    let launch = session("launch");
    let start = now_ms - 2 * HOUR;
    store.begin_session(&launch, start).unwrap();
    for (i, (track, text)) in LINES.iter().enumerate() {
        let segment = Segment {
            id: SegmentId::new(format!("S{i}")).unwrap(),
            revision: RevisionNumber::FIRST,
            track: *track,
            start_ms: i as u64 * 7_000,
            stability: Stability::Final,
            text: (*text).into(),
        };
        store.record_segment(&launch, &segment).unwrap();
    }
    let (saver, _acks) = Saver::spawn(store, book, || {});
    for (id, title, text, age) in NOTES.iter().rev() {
        let command = Command::Create {
            id: CommandId::new(format!("create-{id}")).unwrap(),
            session: session(id),
            note: NoteId::new(format!("note-{id}")).unwrap(),
            date: NoteDate::new(now_ms - age * HOUR, 60, "Europe/Paris").unwrap(),
            author: AuthorId::new("moi").unwrap(),
            content: Content {
                title: (*title).into(),
                project: ProjectId::new(if *id == "one" { "Team" } else { "Zveno" }).ok(),
                blocks: vec![Block {
                    id: BlockId::new("corps").unwrap(),
                    text: (*text).into(),
                    visibility: Visibility::Private,
                }],
            },
        };
        assert!(saver.send(Request::Apply(command)).is_ok());
    }
    let (mut store, _) = saver.close();
    for (n, (kind, text, line)) in ITEMS.iter().enumerate() {
        let kind = match *kind {
            "decision" => Kind::Decision,
            "question" => Kind::OpenQuestion,
            _ => Kind::Action {
                owner: None,
                due: None,
            },
        };
        let evidence = Evidence {
            source: SourceRef::Segment {
                segment: SegmentId::new(format!("S{line}")).unwrap(),
                revision: RevisionNumber::FIRST,
            },
            quote: LINES[*line].1.into(),
        };
        let id = ProposalId::new(format!("demo-{n}")).unwrap();
        let item = Proposal::new(id, launch.clone(), kind, *text, vec![evidence]).unwrap();
        store.save_proposal(&item).unwrap();
    }
    store.end_session(&launch, start + 90_000).unwrap();
    NoteId::new("note-launch").unwrap()
}

#[allow(dead_code)]
fn main() {
    let Some(dir) = std::env::args().nth(1) else {
        eprintln!("Usage : demo DOSSIER");
        std::process::exit(2);
    };
    let dir = Path::new(&dir);
    if dir.exists() {
        eprintln!("{} existe déjà : choisir un dossier neuf.", dir.display());
        std::process::exit(1);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    populate(dir, now);
    println!("zveno --dossier {}", dir.display());
}
