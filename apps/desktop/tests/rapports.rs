//! C06 et C07. Le modèle est un script local sans accès à un périphérique.
mod common;
use carnet_core::{NoteId, RevisionNumber};
use common::*;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use zveno::inference::{LocalConfig, LocalTransport};
use zveno::storage::{Ack, Acks, ChangePassage, Erasure, ReportState, Request, Saver, Store};
use zveno::ui::Carnet;

fn note(id: &str) -> NoteId {
    NoteId::new(format!("note-{id}")).unwrap()
}
fn engine(dir: &Path, script: &str) -> Arc<LocalTransport> {
    let model = dir.join("moteur.sh");
    std::fs::write(&model, script).unwrap();
    Arc::new(LocalTransport::new(LocalConfig {
        program: "/bin/sh".into(),
        model,
        gpu: false,
        gpu_program: None,
    }))
}
const GOOD: &str = r#"printf '1\t1\t1\tready\n'
while read n; do
    head -c "$n" >/dev/null
    printf '1\t1\t1\t{"resume":"Compte rendu fictif.","points":[]}\n'
done
"#;
fn open(dir: &Path) -> (Saver, Acks) {
    let (store, book) = Store::open(dir).unwrap();
    Saver::spawn(store, book, || {})
}
fn next(acks: &Acks) -> Ack {
    acks.recv_timeout(Duration::from_secs(5)).unwrap()
}
fn start(saver: &Saver, acks: &Acks, id: &str, local: Arc<LocalTransport>) {
    saver
        .send(Request::StartReport {
            session: sid(id),
            note: note(id),
            local,
        })
        .unwrap();
    assert!(matches!(
        next(acks),
        Ack::Report {
            result: Ok(ReportState::Running(_)),
            ..
        }
    ));
}
fn ready(acks: &Acks) -> (String, RevisionNumber, bool) {
    match next(acks) {
        Ack::Report {
            result:
                Ok(ReportState::Ready {
                    generation,
                    base,
                    compare,
                    ..
                }),
            ..
        } => (generation, base, compare),
        other => panic!("{other:?}"),
    }
}

#[test]
fn trois_generations_correction_export_et_redemarrage() {
    let dir = scratch("c06", "identite");
    populate(&dir, &["A"]);
    let local = engine(&dir, GOOD);
    for turn in 0..3 {
        let (saver, acks) = open(&dir);
        start(&saver, &acks, "A", local.clone());
        let (generation, expected, compare) = ready(&acks);
        assert!(!compare);
        assert_eq!(expected.get(), 2 + turn);
        saver
            .send(Request::InsertReport {
                note: note("A"),
                generation,
                expected,
                append: false,
            })
            .unwrap();
        let Ack::InsertedReport {
            result: Ok(done), ..
        } = next(&acks)
        else {
            panic!()
        };
        assert_eq!(done.text.matches("## Compte rendu").count(), 1);
        assert!(done.text.starts_with("MARQ-REV-A\n\n"));
    }
    let (saver, acks) = open(&dir);
    let human = "## Compte rendu\n\nCorrection à moi  \n\t";
    let gate = dir.join("accord");
    let script = format!(
        "while [ ! -f '{}' ]; do sleep 0.02; done\n{GOOD}",
        gate.display()
    );
    start(&saver, &acks, "A", engine(&dir, &script));
    apply(&saver, &acks, edit("A", "correction", 5, human)).unwrap();
    std::fs::write(gate, b"").unwrap();
    let (generation, base, compare) = ready(&acks);
    assert!(compare);
    assert_eq!(base.get(), 5);
    for append in [false, true] {
        saver
            .send(Request::InsertReport {
                note: note("A"),
                generation: generation.clone(),
                expected: RevisionNumber::new(6).unwrap(),
                append,
            })
            .unwrap();
        let Ack::InsertedReport { result, .. } = next(&acks) else {
            panic!()
        };
        assert_eq!(result.is_ok(), append);
    }
    drop(saver);
    let (_, book) = Store::open(&dir).unwrap();
    let rev = book.current(&note("A")).unwrap();
    assert_eq!(rev.content().blocks[0].text, human);
    let export = carnet_core::export::document(
        rev,
        book.date(&note("A")).unwrap(),
        &[],
        carnet_core::export::Choice {
            include_private: true,
            follow_up: false,
        },
    );
    assert!(export.contains(human));
}

#[test]
fn deux_notes_recuperees_une_seule_fois_sans_moteur() {
    let dir = scratch("c07", "notes");
    populate(&dir, &["A", "B"]);
    let (saver, acks) = open(&dir);
    let local = engine(&dir, GOOD);
    for id in ["A", "B"] {
        start(&saver, &acks, id, local.clone());
        ready(&acks);
    }
    drop(saver);
    for _ in 0..2 {
        let (store, book) = Store::open(&dir).unwrap();
        let mut ui = Carnet::new(store, book, || {});
        ui.open(&note("B"));
        ui.tick(std::time::Instant::now());
        let (_, book) = ui.shutdown().unwrap();
        for id in ["A", "B"] {
            let rev = book.current(&note(id)).unwrap();
            assert_eq!(rev.number().get(), 3);
            assert_eq!(rev.content().blocks.len(), 2);
            assert!(
                rev.content().blocks[1]
                    .text
                    .contains("Compte rendu fictif.")
            );
        }
    }
}

#[test]
fn une_source_corrigee_ou_purgee_invalide_le_resultat() {
    for mode in ["retrait", "purge", "correction", "suppression"] {
        let dir = scratch("c07", mode);
        populate(&dir, &["A"]);
        let (saver, acks) = open(&dir);
        start(&saver, &acks, "A", engine(&dir, GOOD));
        let (generation, expected, _) = ready(&acks);
        if matches!(mode, "purge" | "suppression") {
            erase(
                &saver,
                &acks,
                "A",
                if mode == "purge" {
                    Erasure::Verbatim
                } else {
                    Erasure::Session
                },
            )
            .unwrap();
        } else {
            let s = segment("A");
            saver
                .send(Request::ChangePassage(ChangePassage {
                    session: sid("A"),
                    id: s.id,
                    expected: s.revision,
                    text: (mode == "correction").then(|| "Autre".to_owned()),
                }))
                .unwrap();
            assert!(matches!(
                next(&acks),
                Ack::PassageChanged { result: Ok(()), .. }
            ));
        }
        saver
            .send(Request::InsertReport {
                note: note("A"),
                generation,
                expected,
                append: false,
            })
            .unwrap();
        assert!(matches!(
            next(&acks),
            Ack::InsertedReport { result: Err(_), .. }
        ));
        drop(saver);
        assert!(!raw_contains(&dir, "Compte rendu fictif."));
    }
}

#[test]
fn erreur_sqlite_a_l_insertion_puis_reprise() {
    let dir = scratch("c07", "sqlite");
    populate(&dir, &["A"]);
    let (saver, acks) = open(&dir);
    start(&saver, &acks, "A", engine(&dir, GOOD));
    let (generation, expected, _) = ready(&acks);
    let db = rusqlite::Connection::open(dir.join("carnet.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER panne BEFORE INSERT ON revisions BEGIN SELECT RAISE(ABORT,'fictif'); END;",
    )
    .unwrap();
    saver
        .send(Request::InsertReport {
            note: note("A"),
            generation,
            expected,
            append: false,
        })
        .unwrap();
    assert!(matches!(
        next(&acks),
        Ack::InsertedReport { result: Err(_), .. }
    ));
    db.execute_batch("DROP TRIGGER panne").unwrap();
    drop((db, saver));
    let (store, book) = Store::open(&dir).unwrap();
    let mut ui = Carnet::new(store, book, || {});
    ui.tick(std::time::Instant::now());
    let (_, book) = ui.shutdown().unwrap();
    assert_eq!(book.current(&note("A")).unwrap().number().get(), 3);
}

#[test]
fn panne_moteur_ou_fermeture_signalee_sans_relance() {
    for (mode, script) in [("panne", "exit 1"), ("fermeture", "exec sleep 30")] {
        let dir = scratch("c07", mode);
        populate(&dir, &["A"]);
        let (saver, acks) = open(&dir);
        start(&saver, &acks, "A", engine(&dir, script));
        if mode == "panne" {
            assert!(matches!(
                next(&acks),
                Ack::Report {
                    result: Err(zveno::storage::ReportError::Engine(
                        zveno::inference::TransportError::Engine
                    )),
                    ..
                }
            ));
        }
        drop(saver);
        let (store, book) = Store::open(&dir).unwrap();
        drop((book, store));
        let db = rusqlite::Connection::open(dir.join("carnet.sqlite3")).unwrap();
        let state: String = db
            .query_row("SELECT state FROM report_jobs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(state, "interrupted");
    }
}

#[test]
fn quinze_actions_et_deux_decisions() {
    use carnet_core::SegmentId;
    let dir = scratch("c17", "quinze");
    populate(&dir, &["A"]);
    let (mut store, book) = Store::open(&dir).unwrap();
    let mut statements = vec![
        "On conserve l’API historique.".to_owned(),
        "On abandonne l’API historique.".to_owned(),
        "Alice doit valider l’API historique vendredi.".to_owned(),
    ];
    statements.extend((2..=15).map(|i| format!("Valider l’API historique pour le compte {i}")));
    let mut points = vec![];
    for (i, text) in statements.iter().enumerate() {
        let mut source = segment("A");
        source.id = SegmentId::new(format!("p{i}")).unwrap();
        source.start_ms = (i as u64 + 1) * 1_000;
        source.text = text.clone();
        store.record_segment(&sid("A"), &source).unwrap();
        points.push(serde_json::json!({"type":if i<2 {"decision"} else {"action"},"texte":text,"preuves":[i+2]}));
    }
    // Retour hors ordre et doublon strict de la première décision.
    points.push(points[0].clone());
    points.reverse();
    let reply = serde_json::json!({"resume":"Réunion fictive.","points":points});
    let script = format!(
        r#"printf '1\t1\t1\tready\n'
while read n; do
    head -c "$n" >/dev/null
    printf '1\t1\t1\t%s\n' '{reply}'
done
"#
    );
    let (saver, acks) = Saver::spawn(store, book, || {});
    start(&saver, &acks, "A", engine(&dir, &script));
    let Ack::Report {
        result:
            Ok(ReportState::Ready {
                generation,
                base,
                lines,
                text,
                ..
            }),
        ..
    } = next(&acks)
    else {
        panic!()
    };
    assert_eq!(lines.len(), 17);
    assert_eq!(text.matches("\n- ").count(), 17);
    assert_eq!(text.matches("Décisions divergentes").count(), 2);
    assert_eq!(text.matches("\n- [ ] ").count(), 15);
    assert_eq!(text.matches(" · Alice ? · 2026-12-").count(), 1);
    assert_eq!(text.matches(" · Qui ?\n").count(), 14);
    drop(saver);
    // Reprendre le résultat prêt, sans moteur.
    let (saver, acks) = open(&dir);
    saver
        .send(Request::InsertReport {
            note: note("A"),
            generation,
            expected: base,
            append: false,
        })
        .unwrap();
    assert!(matches!(
        next(&acks),
        Ack::InsertedReport { result: Ok(_), .. }
    ));
    drop(saver);
    let (store, book) = Store::open(&dir).unwrap();
    let page = store.review_page(&book, &note("A")).unwrap();
    assert_eq!(page.report.len(), 17);
    let mut ui = Carnet::new(store, book, || {});
    ui.open(&note("A"));
    for (line, statement) in page.report.iter().zip(&statements) {
        assert!(line.label.starts_with(statement));
        assert_eq!(line.proofs.len(), 1);
        let proof = &line.proofs[0];
        assert!(proof.current);
        ui.show_transcript(Some(proof.citation.segment.clone()));
        let start = std::time::Instant::now();
        while ui.selected_passage().is_none() {
            assert!(start.elapsed() < Duration::from_secs(3));
            ui.tick(std::time::Instant::now());
            std::thread::sleep(Duration::from_millis(5));
        }
        let source = &ui.selected_passage().unwrap().segment;
        assert_eq!(source.text, *statement);
        assert_eq!(source.revision, proof.citation.revision);
        assert_eq!(source.start_ms, proof.citation.start_ms);
    }
    let (mut store, book) = ui.shutdown().unwrap();
    let change = ChangePassage {
        session: sid("A"),
        id: SegmentId::new("p1").unwrap(),
        expected: RevisionNumber::FIRST,
        text: Some("Autre choix.".into()),
    };
    store.change_passage(&change).unwrap();
    let updated = store.review_page(&book, &note("A")).unwrap();
    assert_eq!(updated.report.len(), 17);
    assert!(!updated.report[1].proofs[0].current);
    assert_eq!(
        updated
            .report
            .iter()
            .filter(|l| l.proofs[0].current)
            .count(),
        16
    );
    store
        .change_passage(&ChangePassage {
            text: None,
            expected: RevisionNumber::new(2).unwrap(),
            ..change
        })
        .unwrap();
    assert_eq!(
        store.review_page(&book, &note("A")).unwrap().report.len(),
        16
    );
    store.erase(&sid("A"), Erasure::Verbatim, T0 + DAY).unwrap();
    assert!(
        store
            .review_page(&book, &note("A"))
            .unwrap()
            .report
            .is_empty()
    );
    assert_eq!(
        book.current(&note("A"))
            .unwrap()
            .content()
            .blocks
            .last()
            .unwrap()
            .text,
        text
    );
}

/// Note avec un compte rendu de trois actions, ouverte dans l'interface.
fn actions_notebook(name: &str) -> (Carnet, eframe::egui::Context) {
    use carnet_core::{SegmentId, Track};
    let dir = scratch("e03", name);
    populate(&dir, &["A"]);
    let (mut store, book) = Store::open(&dir).unwrap();
    let heard = [
        "Kevin, il faut finir le sprint demain.",
        "J'ajoute des artefacts dans les PR, avec Jason.",
        "Il y a beaucoup de support.",
    ];
    for (i, text) in heard.iter().enumerate() {
        let mut source = segment("A");
        source.id = SegmentId::new(format!("p{i}")).unwrap();
        source.start_ms = (i as u64 + 1) * 60_000;
        source.track = Track::Microphone;
        source.text = text.to_string();
        store.record_segment(&sid("A"), &source).unwrap();
    }
    let action = |text: &str, proof: usize| serde_json::json!({"type":"action","texte":text,"preuves":[proof]});
    let reply = serde_json::json!({"resume":"Réunion fictive.","points":[
        action("Kevin doit finir le sprint demain.", 2),
        action("Ajouter des artefacts dans les PR.", 3),
        action("Support identifié sur le sprint.", 4),
    ]});
    // Entre apostrophes dans le script : aucune n'est dans la réponse.
    let script = format!(
        "printf '1\\t1\\t1\\tready\\n'\nwhile read n; do head -c \"$n\" >/dev/null; printf '1\\t1\\t1\\t%s\\n' '{reply}'; done\n"
    );
    let (saver, acks) = Saver::spawn(store, book, || {});
    start(&saver, &acks, "A", engine(&dir, &script));
    ready(&acks);
    drop(saver);
    let (store, book) = Store::open(&dir).unwrap();
    let mut ui = Carnet::new(store, book, || {});
    ui.open(&note("A"));
    let ctx = eframe::egui::Context::default();
    until(&mut ui, &ctx, |ui, _| {
        ui.text().unwrap().contains("Kevin ?")
    });
    (ui, ctx)
}

/// Dessine jusqu'à l'état attendu et rend les textes affichés.
fn until(
    ui: &mut Carnet,
    ctx: &eframe::egui::Context,
    done: impl Fn(&Carnet, &str) -> bool,
) -> String {
    let start = std::time::Instant::now();
    loop {
        let input = common::window::screen(1200., 1600., vec![]);
        let texts = common::window::texts(ctx.run_ui(input, |ui_| ui.frame(ui_)));
        let text: String = texts.into_iter().map(|(t, _)| t + "\n").collect();
        if done(ui, &text) {
            return text;
        }
        assert!(start.elapsed().as_secs() < 5, "{text}\n{:?}", ui.text());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn actions_confirmees_une_par_une_avec_leurs_sources() {
    use zveno::ui::actions::Answer;
    let (mut ui, ctx) = actions_notebook("fiches");
    ui.show_preview = true;
    let page = until(&mut ui, &ctx, |_, t| t.contains("Vérifier 3 actions"));
    assert!(page.contains("Kevin ?") && page.contains("Qui ?"), "{page}");
    assert!(!page.contains("non précisé") && !page.contains("[ ]"));

    ui.check_actions();
    let card = until(&mut ui, &ctx, |_, t| t.contains("il faut finir le sprint"));
    assert!(card.contains("Action 1 sur 3") && card.contains("01:00 · Moi"));
    ui.answer_action(Answer::Confirm);
    let day = carnet_core::actions::iso(carnet_core::actions::from_iso("2026-12-18").unwrap());
    let text = ui.text().unwrap().to_owned();
    assert!(
        text.contains(&format!(
            "- [ ] Kevin doit finir le sprint demain. · **Kevin** · {day}\n"
        )),
        "{text}"
    );

    // La note a changé : le passage de l'action suivante est toujours là, avec ses noms.
    let card = until(&mut ui, &ctx, |_, t| t.contains("Action 2 sur 3"));
    assert!(card.contains("J'ajoute des artefacts"), "{card}");
    assert!(card.contains("Jason\n") && card.contains("Moi\n"), "{card}");
    // Une date illisible ne valide rien.
    ui.fill_action("Jason", "un de ces jours");
    ui.answer_action(Answer::Confirm);
    assert!(ui.action_checked().is_some() && ui.text() == Some(text.as_str()));
    ui.fill_action("Jason", "15 janvier 2027");
    ui.answer_action(Answer::Confirm);
    assert!(ui.text().unwrap().contains(" · **Jason** · 2027-01-15\n"));

    let before = ui.text().unwrap().to_owned();
    ui.answer_action(Answer::NotAnAction);
    assert_eq!(ui.action_checked(), None);
    assert!(!ui.text().unwrap().contains("Support identifié"));
    until(&mut ui, &ctx, |_, t| t.contains("Action retirée"));
    ui.undo_removal();
    assert_eq!(ui.text(), Some(before.as_str()));

    let (_, book) = ui.shutdown().unwrap();
    let rev = book.current(&note("A")).unwrap();
    let mail = carnet_core::export::follow_up(rev, book.date(&note("A")).unwrap(), &[]);
    assert!(mail.contains("- Ajouter des artefacts dans les PR. (Jason, 2027-01-15)"));
    // Une action encore en question ne part pas, ni le reste de la note.
    assert!(
        !mail.contains("Support identifié") && !mail.contains("MARQ-REV"),
        "{mail}"
    );
}

#[test]
fn passer_toutes_les_actions_ne_change_rien() {
    use zveno::ui::actions::Answer;
    let (mut ui, _) = actions_notebook("passer");
    let text = ui.text().unwrap().to_owned();
    ui.check_actions();
    for _ in 0..3 {
        assert!(ui.action_checked().is_some());
        ui.answer_action(Answer::Skip);
    }
    assert_eq!(ui.action_checked(), None);
    assert_eq!(ui.text(), Some(text.as_str()));
}
