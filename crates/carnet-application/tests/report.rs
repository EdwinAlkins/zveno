use carnet_application::*;
use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, NoteDate, NoteId, Notebook, Pending,
    RevisionNumber, Segment, SegmentId, SessionId, Stability, Track, Visibility,
};

struct Memory {
    fail: bool,
    reserved: bool,
}
impl Repository for Memory {
    type Error = &'static str;
    fn reserve(
        &mut self,
        _: &Prepare<'_>,
        base: RevisionNumber,
        sources: &[Segment],
    ) -> Result<String, Self::Error> {
        assert_eq!(base, RevisionNumber::FIRST);
        assert_eq!(sources.len(), 1);
        assert!(!self.reserved);
        self.reserved = true;
        Ok("rapport-test".into())
    }
    fn commit(&mut self, _: &Pending, generation: &str) -> Result<(), Self::Error> {
        assert_eq!(generation, "rapport-test");
        if self.fail || !self.reserved {
            return Err("écriture refusée");
        }
        self.reserved = false;
        Ok(())
    }
}
struct Script;
impl Provider for Script {
    type Error = ();
    fn extract(&self, _: &[String], passages: &[String]) -> Result<CatchUp, ()> {
        assert_eq!(passages, ["Le contrat est signé."]);
        Ok(CatchUp {
            summary: "Contrat signé.".into(),
            points: vec![],
        })
    }
}

#[test]
fn refus_puis_insertion_sans_relance_et_sans_fenetre() {
    let mut repo = Memory {
        fail: true,
        reserved: false,
    };
    let mut book = Notebook::default();
    let note = NoteId::new("n").unwrap();
    let session = SessionId::new("s").unwrap();
    book.apply(Command::Create {
        session: session.clone(),
        note: note.clone(),
        date: NoteDate::new(0, 0, "UTC").unwrap(),
        id: CommandId::new("c").unwrap(),
        author: AuthorId::new("humain").unwrap(),
        content: Content {
            title: "Contrat".into(),
            project: None,
            blocks: vec![Block {
                id: BlockId::new("b").unwrap(),
                text: "Note".into(),
                visibility: Visibility::Shareable,
            }],
        },
    })
    .unwrap();
    let source = Segment {
        id: SegmentId::new("p").unwrap(),
        revision: RevisionNumber::FIRST,
        track: Track::Output,
        start_ms: 0,
        stability: Stability::Final,
        text: "Le contrat est signé.".into(),
    };
    let command = || Prepare {
        session: &session,
        note: &note,
    };
    assert!(matches!(
        prepare(&mut repo, &book, command(), vec![]),
        Err(Error::Empty)
    ));
    let job = prepare(&mut repo, &book, command(), vec![source]).unwrap();
    let result = draft(&Script, &[], &job.sources, &|_, _| {}).unwrap();
    let ready = || Ready {
        generation: job.generation.clone(),
        base: RevisionNumber::FIRST,
        text: result.summary.clone(),
        compare: false,
    };
    let insert_once = || Insert {
        note: &note,
        generation: &job.generation,
        expected: RevisionNumber::FIRST,
        append: false,
    };
    assert!(matches!(
        insert(&mut repo, &mut book, insert_once(), ready()),
        Err(Error::Storage("écriture refusée"))
    ));
    assert_eq!(book.current(&note).unwrap().number(), RevisionNumber::FIRST);
    repo.fail = false;
    let done = insert(&mut repo, &mut book, insert_once(), ready()).unwrap();
    assert_eq!(done.text, "Note\n\nContrat signé.");
    assert_eq!(done.revision.get(), 2);
    assert!(matches!(
        insert(&mut repo, &mut book, insert_once(), ready()),
        Err(Error::Stale)
    ));
}

#[test]
fn rapport_long_conserve_le_debut_et_la_fin_sans_condensation_hors_budget() {
    use std::cell::RefCell;
    struct Echo(RefCell<String>);
    impl Provider for Echo {
        type Error = ();
        fn extract(&self, _: &[String], passages: &[String]) -> Result<CatchUp, ()> {
            assert!(passages.iter().map(|s| s.len() + 8).sum::<usize>() + 64 <= CONTEXT_BYTES);
            self.0.borrow_mut().push_str(&passages.concat());
            let i = self.0.borrow().len();
            Ok(CatchUp {
                summary: format!("Section {i} {}", "x".repeat(1500)),
                points: vec![],
            })
        }
    }
    let echo = Echo(RefCell::default());
    let passages = ["Début".into(), "é🦀".repeat(10_000), "Fin".into()];
    let sources: Vec<_> = passages
        .iter()
        .enumerate()
        .map(|(i, text)| Segment {
            id: SegmentId::new(i.to_string()).unwrap(),
            revision: RevisionNumber::FIRST,
            track: Track::Output,
            start_ms: i as u64,
            stability: Stability::Final,
            text: text.clone(),
        })
        .collect();
    let result = draft(&echo, &[], &sources, &|_, _| {}).unwrap();
    assert_eq!(*echo.0.borrow(), passages.concat());
    assert!(result.summary.starts_with("Section 6 "));
    assert!(result.summary.contains("Section 60009 "));
}

#[test]
fn notes_personnelles_rapprochees_sans_devenir_des_propos() {
    use std::cell::RefCell;
    struct Spy(RefCell<Vec<Vec<String>>>);
    impl Provider for Spy {
        type Error = ();
        fn extract(&self, notes: &[String], passages: &[String]) -> Result<CatchUp, ()> {
            let used = passages.iter().map(|s| s.len() + 8).sum::<usize>()
                + notes.iter().map(|s| s.len() + 3).sum::<usize>();
            assert!(used + 64 + 350 <= CONTEXT_BYTES);
            self.0.borrow_mut().push(notes.to_vec());
            Ok(CatchUp {
                summary: "Résumé.".into(),
                points: vec![],
            })
        }
    }
    let sources: Vec<_> = (0..100)
        .map(|i| Segment {
            id: SegmentId::new(i.to_string()).unwrap(),
            revision: RevisionNumber::FIRST,
            track: Track::Output,
            start_ms: i * 1000,
            stability: Stability::Final,
            text: match i {
                5 => "Le budget dépasse les prévisions.".into(),
                90 => "Je relance Thomas demain.".into(),
                _ => format!("Phrase banale {i} {}", "é".repeat(40)),
            },
        })
        .collect();
    let notes = ["Budget à vérifier", "Relancer Thomas", "Appeler Zoé"].map(String::from);
    let spy = Spy(RefCell::default());
    let result = draft(&spy, &notes, &sources, &|_, _| {}).unwrap();
    let calls = spy.0.borrow();
    // Chaque tranche ne reçoit que les notes dont elle parle, la condensation aucune.
    assert_eq!(calls[0], ["Budget à vérifier"]);
    assert!(calls.iter().any(|n| n == &["Relancer Thomas"]));
    assert!(calls.last().unwrap().is_empty());
    assert!(calls.iter().flatten().all(|n| n != "Appeler Zoé"));
    let plain = carnet_core::report::compose(&result.summary, result.points.clone(), false, 0);
    assert!(plain.text.contains(
        "### Vos notes dans la réunion\n\n- « Budget à vérifier »\n\n- « Relancer Thomas »\n\n"
    ));
    let doc = carnet_core::report::compose(&result.summary, result.points, true, 0);
    assert_eq!(plain.links.len(), doc.links.len());
    assert!(doc.text.contains(
        "### Vos notes dans la réunion\n\n- « Budget à vérifier »\n  Verbatim · 00:05\n\n- « Relancer Thomas »\n  Verbatim · 01:30"
    ));
    assert!(!doc.text.contains("Zoé"));
    assert_eq!(doc.links[1].evidence[0].segment.as_str(), "90");
}
