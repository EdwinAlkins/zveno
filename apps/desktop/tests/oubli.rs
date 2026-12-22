//! D01 · purge du verbatim et suppression complète. Marqueurs fictifs, base temporaire.

use std::path::PathBuf;
use std::process::{Command as Process, Stdio};
use std::time::Duration;

use carnet_core::{NoteId, SegmentId};
use zveno::storage::{Erasure, Filter, Inventory, Saver, Store, StoreError};

mod common;

use common::*;

fn scratch(name: &str) -> PathBuf {
    common::scratch("d01", name)
}

#[test]
fn inventaire_par_seance_avec_un_marqueur_par_type() {
    let dir = scratch("inventaire");
    populate(&dir, &["A", "B"]);
    let (store, _) = Store::open(&dir).unwrap();

    let full = Inventory {
        notes: 1,
        revisions: 2,
        blocks: 2,
        segments: 1,
        proposals: 2,
        evidence: 2,
        search_entries: 2,
        residue: false,
    };
    assert_eq!(store.inventory(&sid("A")).unwrap(), full);
    assert_eq!(store.inventory(&sid("B")).unwrap(), full);
    assert_eq!(store.load_proposals(&sid("A")).unwrap().len(), 2);
    assert!(
        store
            .load_transcript(&sid("A"))
            .unwrap()
            .current(&SegmentId::new("S1").unwrap())
            .is_some()
    );
    for marker in ["MARQ-NOTE-A", "MARQ-REV-A", "MARQ-SEG-A", "MARQ-PROP-A"] {
        assert!(
            raw_contains(&dir, marker),
            "{marker} attendu avant effacement"
        );
    }
}

#[test]
fn purge_du_verbatim_garde_la_note_et_retire_les_derives() {
    let dir = scratch("purge");
    populate(&dir, &["A", "B"]);
    let (mut store, _) = Store::open(&dir).unwrap();

    // Prévenir de la perte des preuves avant d'agir.
    let impact = store.verbatim_impact(&sid("A")).unwrap();
    assert_eq!(
        (impact.segments, impact.proposals, impact.evidence),
        (1, 1, 1)
    );
    assert_eq!((impact.notes, impact.revisions), (0, 0));
    assert_eq!(impact.search_entries, 1);

    let removed = store
        .erase(&sid("A"), Erasure::Verbatim, T0 + 2 * DAY)
        .unwrap();
    assert_eq!(removed, impact);

    let left = store.inventory(&sid("A")).unwrap();
    assert_eq!(left.search_entries, 1);
    assert!(
        store
            .search("MARQ-SEG-A", &Filter::default(), 1)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store
            .search("MARQ-REV-A", &Filter::default(), 1)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        (left.notes, left.revisions, left.blocks),
        (1, 2, 2),
        "note relue conservée"
    );
    assert_eq!((left.segments, left.proposals, left.evidence), (0, 1, 1));
    let kept = store.load_proposals(&sid("A")).unwrap();
    assert_eq!(kept[0].id().as_str(), "P-note");
    assert_eq!(
        store.inventory(&sid("B")).unwrap().segments,
        1,
        "séance voisine intacte"
    );

    // Résultats tardifs : verbatim et dérivés refusés, notes encore utilisables.
    assert!(matches!(
        store.record_segment(&sid("A"), &segment("A")),
        Err(StoreError::Erased)
    ));
    assert!(matches!(
        store.save_proposal(&from_segment("A")),
        Err(StoreError::Erased)
    ));
    store.save_proposal(&from_note("A")).unwrap();
    for marker in ["MARQ-SEG-A", "MARQ-PROP-A"] {
        assert!(
            !raw_contains(&dir, marker),
            "{marker} encore lisible dans les fichiers"
        );
    }
    assert!(raw_contains(&dir, "MARQ-REV-A"));
    assert!(raw_contains(&dir, "MARQ-SEG-B"));

    let (store, book) = {
        drop(store);
        Store::open(&dir).unwrap()
    };
    let (saver, acks) = Saver::spawn(store, book, || {});
    assert_eq!(apply(&saver, &acks, edit("A", "e-A2", 2, "suite")), Ok(3));
    // Seconde purge : rien à retirer, aucun échec.
    assert_eq!(
        erase(&saver, &acks, "A", Erasure::Verbatim),
        Ok(Inventory::default())
    );
}

#[test]
fn suppression_complete_sans_resurrection_puis_seconde_suppression() {
    let dir = scratch("complete");
    populate(&dir, &["A", "B"]);
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});

    let removed = erase(&saver, &acks, "A", Erasure::Session).unwrap();
    assert_eq!(removed.search_entries, 2);
    assert_eq!(
        (
            removed.notes,
            removed.revisions,
            removed.segments,
            removed.proposals
        ),
        (1, 2, 1, 2)
    );

    // Rejeu de la création d'origine, édition tardive : rien n'est recréé.
    for late in [create("A"), edit("A", "e-tard", 2, "MARQ-TARD-A")] {
        let err = apply(&saver, &acks, late).unwrap_err();
        assert!(err.contains("Erased") || err.contains("supprimée"), "{err}");
    }
    assert_eq!(
        erase(&saver, &acks, "A", Erasure::Session),
        Ok(Inventory::default())
    );
    assert_eq!(
        erase(&saver, &acks, "A", Erasure::Verbatim),
        Ok(Inventory::default())
    );
    let (mut store, book) = saver.close();
    assert!(book.is_erased(&sid("A")));
    assert!(matches!(
        store.begin_session(&sid("A"), T0),
        Err(StoreError::Erased)
    ));
    assert!(matches!(
        store.record_segment(&sid("A"), &segment("A")),
        Err(StoreError::Erased)
    ));
    assert!(matches!(
        store.save_proposal(&from_note("A")),
        Err(StoreError::Erased)
    ));
    drop(store);

    // Après réouverture : séance absente, toujours refusée, voisine intacte.
    let (store, book) = Store::open(&dir).unwrap();
    assert_eq!(store.inventory(&sid("A")).unwrap(), Inventory::default());
    assert_eq!(store.inventory(&sid("B")).unwrap().notes, 1);
    assert!(book.current(&NoteId::new("note-A").unwrap()).is_err());
    assert!(book.is_erased(&sid("A")));
    assert!(!store.unfinished_sessions().unwrap().contains(&sid("A")));
    for marker in [
        "MARQ-NOTE-A",
        "MARQ-REV-A",
        "MARQ-SEG-A",
        "MARQ-PROP-A",
        "MARQ-TARD-A",
    ] {
        assert!(!raw_contains(&dir, marker), "{marker} encore lisible");
        assert!(
            store
                .search(marker, &Filter::default(), 1)
                .unwrap()
                .is_empty()
        );
    }
    assert!(raw_contains(&dir, "MARQ-NOTE-B"));
    store.integrity_check().unwrap();
}

#[test]
fn echeance_simulee_sans_duree_imposee() {
    let dir = scratch("echeance");
    populate(&dir, &["A", "B"]);
    let (mut store, _) = Store::open(&dir).unwrap();
    store.end_session(&sid("B"), T0 + 10 * DAY).unwrap(); // déjà terminée à T0 + 1 j : sans effet

    // Horloge simulée : ni A ni B ne sont échues 1 h après leur fin pour un âge de 30 j.
    assert!(
        store
            .expired_verbatim(T0 + DAY + 3_600_000, 30 * DAY)
            .unwrap()
            .is_empty()
    );
    let due = store.expired_verbatim(T0 + 31 * DAY, 30 * DAY).unwrap();
    assert_eq!(due, vec![sid("A"), sid("B")]);

    store
        .erase(&sid("A"), Erasure::Verbatim, T0 + 31 * DAY)
        .unwrap();
    assert_eq!(
        store.expired_verbatim(T0 + 31 * DAY, 30 * DAY).unwrap(),
        vec![sid("B")]
    );
}

const CHILD: &str = "D01_CHILD_DIR";

/// Processus enfant : crée puis efface des séances en boucle, jusqu'à être tué.
#[test]
fn enfant_effacements_en_boucle() {
    let Some(dir) = std::env::var_os(CHILD) else {
        return;
    };
    let dir = PathBuf::from(dir);
    for i in 0..10_000usize {
        let s = format!("K{i}");
        populate(&dir, &[s.as_str()]);
        println!("\npeuplee {s}");
        let (mut store, _) = Store::open(&dir).unwrap();
        let mode = if i % 2 == 0 {
            Erasure::Session
        } else {
            Erasure::Verbatim
        };
        store.erase(&sid(&s), mode, T0).unwrap();
        println!("\neffacee {s}");
    }
}

#[test]
fn interruption_pendant_les_effacements_puis_reprise() {
    use std::io::{BufRead, BufReader};
    let exe = std::env::current_exe().unwrap();
    let mut summary = Vec::new();
    for (run, kill_after) in [40u64, 150, 400, 900].into_iter().enumerate() {
        let dir = scratch(&format!("interruption-{run}"));
        let mut child = Process::new(&exe)
            .args([
                "--exact",
                "enfant_effacements_en_boucle",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, &dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let (started, first) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let mut populated = 0usize;
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if line.starts_with("peuplee ") {
                    if populated == 0 {
                        let _ = started.send(());
                    }
                    populated += 1;
                }
            }
            populated
        });
        // Le délai part de la première séance complète, pas du lancement du processus.
        first
            .recv_timeout(Duration::from_secs(60))
            .expect("première séance");
        std::thread::sleep(Duration::from_millis(kill_after));
        child.kill().unwrap();
        child.wait().unwrap();
        let populated = reader.join().unwrap();

        let (mut store, book) = Store::open(&dir).expect("réouverture après SIGKILL");
        store.integrity_check().unwrap();
        let (mut erased, mut purged, mut whole) = (0, 0, 0);
        // La séance en cours au moment de l'arrêt peut être partielle tant qu'elle n'est pas
        // annoncée « peuplée » : on vérifie les séances annoncées, plus la suivante.
        for i in 0..=populated {
            let s = sid(&format!("K{i}"));
            let inv = store.inventory(&s).unwrap();
            if book.is_erased(&s) {
                assert_eq!(inv, Inventory::default(), "suppression partielle de {s:?}");
                erased += 1;
            } else if i < populated {
                assert_eq!((inv.notes, inv.revisions, inv.blocks), (1, 2, 2), "{s:?}");
                assert_eq!(inv.search_entries, 1 + inv.segments, "{s:?}");
                match inv.segments {
                    1 => {
                        assert_eq!((inv.proposals, inv.evidence), (2, 2), "{s:?}");
                        whole += 1;
                    }
                    0 => {
                        assert_eq!(
                            (inv.proposals, inv.evidence),
                            (1, 1),
                            "dérivé orphelin {s:?}"
                        );
                        purged += 1;
                    }
                    n => panic!("{n} segments dans {s:?}"),
                }
            }
            // Reprise : une seconde suppression complète réussit toujours.
            store.erase(&s, Erasure::Session, T0 + DAY).unwrap();
            assert_eq!(store.inventory(&s).unwrap(), Inventory::default());
        }
        assert!(populated > 0);
        summary.push((kill_after, populated, erased, purged, whole));
    }
    eprintln!("D01 · arrêt après (ms), peuplées, supprimées, purgées, intactes : {summary:?}");
}
