//! Séances fictives partagées par les tests d'oubli et de restauration.
#![allow(dead_code)]

pub mod bus;
pub mod window;

use std::path::{Path, PathBuf};
use std::time::Duration;

use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, Decision, Evidence, Kind, NoteDate,
    NoteId, Proposal, ProposalId, RevisionNumber, Segment, SegmentId, SessionId, SourceRef,
    Stability, Track, Visibility,
};
use zveno::storage::{Ack, Acks, Erasure, Inventory, Request, Saver, Store};

pub const T0: i64 = 1_797_529_200_000;
pub const DAY: i64 = 86_400_000;

pub fn scratch(group: &str, name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(group)
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    dir
}

pub fn sid(s: &str) -> SessionId {
    SessionId::new(s).unwrap()
}

pub fn content(text: &str) -> Content {
    Content {
        title: "Réunion fictive".into(),
        project: None,
        blocks: vec![Block {
            id: BlockId::new("b1").unwrap(),
            text: text.into(),
            visibility: Visibility::Shareable,
        }],
    }
}

pub fn create(session: &str) -> Command {
    Command::Create {
        id: CommandId::new(format!("c-{session}")).unwrap(),
        session: sid(session),
        note: NoteId::new(format!("note-{session}")).unwrap(),
        date: NoteDate::new(T0, 60, "Europe/Paris").unwrap(),
        author: AuthorId::new("moi").unwrap(),
        content: content(&format!("MARQ-NOTE-{session}")),
    }
}

pub fn edit(session: &str, id: &str, parent: u64, text: &str) -> Command {
    Command::Edit {
        id: CommandId::new(id).unwrap(),
        session: sid(session),
        note: NoteId::new(format!("note-{session}")).unwrap(),
        parent: RevisionNumber::new(parent).unwrap(),
        author: AuthorId::new("moi").unwrap(),
        content: content(text),
    }
}

pub fn segment(session: &str) -> Segment {
    Segment {
        id: SegmentId::new("S1").unwrap(),
        revision: RevisionNumber::FIRST,
        track: Track::Output,
        start_ms: 0,
        stability: Stability::Final,
        text: format!("Verbatim MARQ-SEG-{session} entendu."),
    }
}

pub fn from_segment(session: &str) -> Proposal {
    Proposal::new(
        ProposalId::new("P-seg").unwrap(),
        sid(session),
        Kind::Decision,
        format!("MARQ-PROP-{session}"),
        vec![Evidence {
            source: SourceRef::Segment {
                segment: SegmentId::new("S1").unwrap(),
                revision: RevisionNumber::FIRST,
            },
            quote: format!("MARQ-SEG-{session}"),
        }],
    )
    .unwrap()
}

pub fn from_note(session: &str) -> Proposal {
    let mut proposal = Proposal::new(
        ProposalId::new("P-note").unwrap(),
        sid(session),
        Kind::OpenQuestion,
        format!("Question sur la note {session}"),
        vec![Evidence {
            source: SourceRef::Block {
                note: NoteId::new(format!("note-{session}")).unwrap(),
                block: BlockId::new("b1").unwrap(),
                revision: RevisionNumber::new(2).unwrap(),
            },
            quote: format!("MARQ-REV-{session}"),
        }],
    )
    .unwrap();
    proposal.decide(Decision::Accept).unwrap();
    proposal
}

pub fn apply(saver: &Saver, acks: &Acks, command: Command) -> Result<u64, String> {
    saver.send(Request::Apply(command)).map_err(|_| "arrêté")?;
    match acks.recv_timeout(Duration::from_secs(10)).unwrap() {
        Ack::Command { result, .. } => result.map(|a| a.revision.get()),
        other => panic!("{other:?}"),
    }
}

pub fn erase(
    saver: &Saver,
    acks: &Acks,
    session: &str,
    mode: Erasure,
) -> Result<Inventory, String> {
    saver
        .send(Request::Erase {
            session: sid(session),
            mode,
            now_utc_ms: T0 + DAY,
        })
        .map_err(|_| "arrêté")?;
    match acks.recv_timeout(Duration::from_secs(10)).unwrap() {
        Ack::Erased { result, .. } => result,
        other => panic!("{other:?}"),
    }
}

/// Deux séances complètes : note en deux révisions, segment, deux propositions.
pub fn populate(dir: &Path, sessions: &[&str]) {
    let (mut store, book) = Store::open(dir).unwrap();
    for s in sessions {
        store.begin_session(&sid(s), T0).unwrap();
        store.record_segment(&sid(s), &segment(s)).unwrap();
    }
    let (saver, acks) = Saver::spawn(store, book, || {});
    for s in sessions {
        apply(&saver, &acks, create(s)).unwrap();
        apply(
            &saver,
            &acks,
            edit(s, &format!("e-{s}"), 1, &format!("MARQ-REV-{s}")),
        )
        .unwrap();
    }
    let (mut store, _) = saver.close();
    for s in sessions {
        store.save_proposal(&from_segment(s)).unwrap();
        store.save_proposal(&from_note(s)).unwrap();
        store.end_session(&sid(s), T0 + DAY).unwrap();
    }
}

/// Octets des fichiers de la base, y compris le journal WAL s'il existe.
pub fn raw_contains(dir: &Path, marker: &str) -> bool {
    ["carnet.sqlite3", "carnet.sqlite3-wal"].iter().any(|name| {
        std::fs::read(dir.join(name))
            .map(|bytes| bytes.windows(marker.len()).any(|w| w == marker.as_bytes()))
            .unwrap_or(false)
    })
}
