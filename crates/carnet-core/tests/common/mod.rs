//! Monde fictif du cas PDF partagé par les tests de preuves et de synthèse.
#![allow(dead_code)]

use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, Evidence, NoteDate, NoteId, Notebook,
    RevisionNumber, Segment, SegmentId, SessionId, SourceRef, Stability, Track, Transcript,
    Visibility,
};
use serde_json::Value;

pub const CASE: &str = include_str!("../../../../docs/cas/pdf.json");

pub fn rev(n: u64) -> RevisionNumber {
    RevisionNumber::new(n).unwrap()
}

pub fn session(input: &Value) -> SessionId {
    SessionId::new(input["session"].as_str().unwrap()).unwrap()
}

pub struct World {
    pub input: Value,
    pub notebook: Notebook,
    pub pdf: Transcript,
    pub other: Transcript,
}

/// N3 privée et une note partageable fictive « N4 » dans la séance PDF. Segments finaux du cas,
/// une hypothèse S47, et une autre réunion qui contient S45 et S50.
pub fn world() -> World {
    let input: Value = serde_json::from_str(CASE).unwrap();
    let session = session(&input);
    let mut notebook = Notebook::default();
    let n3 = &input["notes"][0];
    let note = |id: &str, block: &str, text: &str, visibility| Command::Create {
        id: CommandId::new(format!("c-{id}")).unwrap(),
        session: session.clone(),
        note: NoteId::new(id).unwrap(),
        date: NoteDate::new(1_797_529_200_000, 60, "Europe/Paris").unwrap(),
        author: AuthorId::new("moi").unwrap(),
        content: Content {
            title: "Point PDF".into(),
            project: None,
            blocks: vec![Block {
                id: BlockId::new(block).unwrap(),
                text: text.into(),
                visibility,
            }],
        },
    };
    let private = if n3["prive"].as_bool().unwrap() {
        Visibility::Private
    } else {
        Visibility::Shareable
    };
    notebook
        .apply(note(
            n3["id"].as_str().unwrap(),
            "b1",
            n3["texte"].as_str().unwrap(),
            private,
        ))
        .unwrap();
    notebook
        .apply(note(
            "N4",
            "b1",
            "Sondage confirmé en réunion.",
            Visibility::Shareable,
        ))
        .unwrap();

    let mut pdf = Transcript::new(session);
    for segment in input["segments"].as_array().unwrap() {
        pdf.record(Segment {
            id: SegmentId::new(segment["id"].as_str().unwrap()).unwrap(),
            revision: rev(segment["revision"].as_u64().unwrap()),
            track: match segment["piste"].as_str().unwrap() {
                "micro" => Track::Microphone,
                _ => Track::Output,
            },
            start_ms: segment["debut_s"].as_u64().unwrap() * 1000,
            stability: Stability::Final,
            text: segment["texte"].as_str().unwrap().into(),
        })
        .unwrap();
    }
    pdf.record(Segment {
        id: SegmentId::new("S47").unwrap(),
        revision: RevisionNumber::FIRST,
        track: Track::Output,
        start_ms: 1_140_000,
        stability: Stability::Hypothesis,
        text: "On fixe le seuil à cinq cents".into(),
    })
    .unwrap();

    let mut other = Transcript::new(SessionId::new("autre-reunion").unwrap());
    for (id, text) in [("S45", "Budget validé."), ("S50", "Livraison en mars.")] {
        other
            .record(Segment {
                id: SegmentId::new(id).unwrap(),
                revision: RevisionNumber::FIRST,
                track: Track::Output,
                start_ms: 0,
                stability: Stability::Final,
                text: text.into(),
            })
            .unwrap();
    }
    World {
        input,
        notebook,
        pdf,
        other,
    }
}

pub fn segment(id: &str, revision: u64, quote: &str) -> Evidence {
    Evidence {
        source: SourceRef::Segment {
            segment: SegmentId::new(id).unwrap(),
            revision: rev(revision),
        },
        quote: quote.into(),
    }
}

pub fn block(note: &str, revision: u64, quote: &str) -> Evidence {
    Evidence {
        source: SourceRef::Block {
            note: NoteId::new(note).unwrap(),
            block: BlockId::new("b1").unwrap(),
            revision: rev(revision),
        },
        quote: quote.into(),
    }
}
