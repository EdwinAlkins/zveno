use zveno_application::*;
use zveno_core::{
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
    let plain = zveno_core::report::compose(&result.summary, result.points.clone(), false, 0);
    assert!(plain.text.contains(
        "### Vos notes dans la réunion\n\n- « Budget à vérifier »\n\n- « Relancer Thomas »\n\n"
    ));
    let doc = zveno_core::report::compose(&result.summary, result.points, true, 0);
    assert_eq!(plain.links.len(), doc.links.len());
    assert!(doc.text.contains(
        "### Vos notes dans la réunion\n\n- « Budget à vérifier »\n  Verbatim · 00:05\n\n- « Relancer Thomas »\n  Verbatim · 01:30"
    ));
    assert!(!doc.text.contains("Zoé"));
    assert_eq!(doc.links[1].evidence[0].segment.as_str(), "90");
}

/// Refuse les tranches de plus de `max` passages et celles qui contiennent « illisible ».
struct Picky {
    max: usize,
    calls: std::cell::RefCell<Vec<usize>>,
}
impl Provider for Picky {
    type Error = &'static str;
    fn extract(&self, _: &[String], passages: &[String]) -> Result<CatchUp, Self::Error> {
        self.calls.borrow_mut().push(passages.len());
        if passages.iter().any(|p| p.contains("panne")) {
            return Err("panne");
        }
        if passages.len() > self.max || passages.iter().any(|p| p.contains("illisible")) {
            return Err("coupée");
        }
        Ok(CatchUp {
            summary: format!("Dès {}.", passages[0]),
            points: vec![CatchUpPoint {
                kind: "point".into(),
                text: format!("Sujet {}", passages[passages.len() - 1]),
                passages: vec![passages.len() - 1],
            }],
        })
    }
    fn retry_shorter(error: &Self::Error) -> bool {
        *error == "coupée"
    }
}

fn numbered(count: u64, odd: Option<(u64, &str)>) -> Vec<Segment> {
    (0..count)
        .map(|i| Segment {
            id: SegmentId::new(i.to_string()).unwrap(),
            revision: RevisionNumber::FIRST,
            track: Track::Output,
            start_ms: i * 1000,
            stability: Stability::Final,
            text: match odd {
                Some((at, text)) if at == i => text.into(),
                _ => format!("p{i}"),
            },
        })
        .collect()
}

#[test]
fn tranche_refusee_coupee_en_deux_sans_perdre_ni_decaler_les_sources() {
    let picky = Picky {
        max: 40,
        calls: Default::default(),
    };
    let steps = std::cell::RefCell::new(vec![]);
    let result = draft(&picky, &[], &numbered(100, None), &|done, total| {
        steps.borrow_mut().push((done, total))
    })
    .unwrap();
    // 80 refusés, relus en 40 et 40, puis les 20 derniers et la condensation des trois résumés.
    assert_eq!(*picky.calls.borrow(), [80, 40, 40, 20, 3]);
    assert_eq!(*steps.borrow(), [(0, 3), (1, 3), (2, 3), (3, 3)]);
    assert!(result.missing.is_empty());
    let doc = zveno_core::report::compose(&result.summary, result.points, false, 0);
    let cited: Vec<_> = doc
        .links
        .iter()
        .map(|l| l.evidence[0].segment.as_str())
        .collect();
    assert_eq!(cited, ["39", "79", "99"]);
}

#[test]
fn extrait_illisible_signale_et_reste_du_compte_rendu_garde() {
    let picky = Picky {
        max: 80,
        calls: Default::default(),
    };
    let sources = numbered(100, Some((50, "illisible")));
    let result = draft(&picky, &[], &sources, &|_, _| {}).unwrap();
    assert_eq!(*picky.calls.borrow(), [80, 40, 40, 20, 20, 20, 3]);
    assert_eq!(result.missing, [(40_000, 59_000)]);
    assert_eq!(result.points.len(), 3);
}

#[test]
fn condensation_refusee_garde_les_resumes_des_tranches() {
    let picky = Picky {
        max: 1,
        calls: Default::default(),
    };
    let result = draft(&picky, &[], &numbered(2, None), &|_, _| {}).unwrap();
    assert_eq!(*picky.calls.borrow(), [2, 1, 1, 2]);
    assert_eq!(result.summary, "Dès p0.\n\nDès p1.");
}

#[test]
fn moteur_inexploitable_ou_en_panne_arrete_sans_insister() {
    let picky = Picky {
        max: 0,
        calls: Default::default(),
    };
    assert!(matches!(
        draft(&picky, &[], &numbered(300, None), &|_, _| {}),
        Err(DraftError::Provider("coupée"))
    ));
    // Une seule tranche essayée : entière, en deux, en quatre.
    assert_eq!(*picky.calls.borrow(), [80, 40, 20, 20, 40, 20, 20]);
    let down = Picky {
        max: 80,
        calls: Default::default(),
    };
    assert!(matches!(
        draft(&down, &[], &numbered(100, Some((0, "panne"))), &|_, _| {}),
        Err(DraftError::Provider("panne"))
    ));
    assert_eq!(*down.calls.borrow(), [80]);
}
