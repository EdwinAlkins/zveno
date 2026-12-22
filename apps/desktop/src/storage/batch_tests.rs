//! C12 · Lots de segments : isolation, pannes et durée.
use super::Store;
use crate::speech::Final;
use carnet_core::{RevisionNumber, Segment, SegmentId, SessionId, Stability, Track};
use std::time::Instant;

fn session(name: &str) -> SessionId {
    SessionId::new(name).unwrap()
}

fn phrase(name: &str, n: u64) -> Final {
    Final {
        session: session(name),
        segment: Segment {
            id: SegmentId::new(format!("micro-{n}")).unwrap(),
            revision: RevisionNumber::FIRST,
            track: Track::Microphone,
            start_ms: n * 1000,
            stability: Stability::Final,
            text: format!("Repère fictif {n}"),
        },
        end_ms: n * 1000 + 500,
    }
}

fn write(store: &mut Store, items: Vec<Final>) -> super::relay::Written {
    store.record_voice(items, &[])
}

fn open(name: &str) -> (std::path::PathBuf, Store) {
    let dir = std::env::temp_dir().join(format!("zveno-c12-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut store, _) = Store::open(&dir).unwrap();
    for id in ["A", "purgee"] {
        store.begin_session(&session(id), 0).unwrap();
    }
    (dir, store)
}

fn stored(store: &Store) -> usize {
    let indexed: i64 = store
        .conn
        .query_row(
            "SELECT count(*) FROM search WHERE kind='segment'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let rows = store.timeline(&session("A")).unwrap().len();
    assert_eq!(rows as i64, indexed, "index et verbatim doivent concorder");
    rows
}

#[test]
fn passage_purge_ou_invalide_ecarte_sans_bloquer_les_suivants() {
    let (dir, mut store) = open("isole");
    store
        .erase(&session("purgee"), super::Erasure::Verbatim, 1)
        .unwrap();
    let mut empty = phrase("A", 2);
    empty.segment.text = " ".into();
    let mut conflict = phrase("A", 1);
    conflict.segment.text = "autre contenu".into();
    let written = write(
        &mut store,
        vec![
            phrase("purgee", 0),
            phrase("A", 1),
            empty,
            conflict,
            phrase("absente", 3),
            phrase("A", 1), // Livraison répétée.
            phrase("A", 4),
        ],
    );
    assert!(written.failed.is_none());
    assert_eq!((written.erased, written.rejected), (1, 3));
    let expected = [phrase("A", 1), phrase("A", 1), phrase("A", 4)];
    assert_eq!(written.saved, expected);
    assert_eq!(stored(&store), 2);
    let kept = &store.timeline(&session("A")).unwrap()[0].segment;
    assert_eq!(kept.text, "Repère fictif 1");
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn disque_plein_puis_reprise_du_lot_entier() {
    let (dir, mut store) = open("plein");
    store.limit_size_to_current(1).unwrap();
    let mut items: Vec<_> = (0..4).map(|n| phrase("A", n)).collect();
    items[2].segment.text = "repère ".repeat(100_000);
    let written = write(&mut store, items.clone());
    assert!(written.saved.is_empty(), "confirmation avant commit");
    let (error, held) = written.failed.unwrap();
    assert!(error.contains("disque plein"));
    assert_eq!(held, items);
    assert_eq!(stored(&store), 0);
    store.remove_size_limit().unwrap();
    assert_eq!(write(&mut store, held).saved, items);
    assert_eq!(stored(&store), 4);
    store.integrity_check().unwrap();
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn echec_au_commit_sans_confirmation_ni_doublon() {
    let (dir, mut store) = open("commit");
    // Contrainte différée : chaque insertion réussit, seul le commit échoue.
    store
        .conn
        .execute_batch(
            "CREATE TABLE panne(s TEXT REFERENCES sessions(id) DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER panne AFTER INSERT ON segments BEGIN
             INSERT INTO panne VALUES('absente'); END;",
        )
        .unwrap();
    let items: Vec<_> = (0..3).map(|n| phrase("A", n)).collect();
    let written = write(&mut store, items.clone());
    assert!(written.saved.is_empty());
    assert_eq!(written.rejected, 0, "la panne ne vient pas des segments");
    assert_eq!(written.failed.unwrap().1, items);
    assert_eq!(stored(&store), 0);
    store.conn.execute_batch("DROP TRIGGER panne").unwrap();
    assert_eq!(write(&mut store, items.clone()).saved, items);
    assert_eq!(write(&mut store, items.clone()).saved, items);
    assert_eq!(stored(&store), 3);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Mesure sur le disque choisi : `TMPDIR=… cargo test --release --lib duree_des_lots --
/// --ignored --nocapture`. L'attente d'un brouillon est celle du lot placé devant lui.
#[test]
#[ignore]
fn duree_des_lots() {
    let (dir, mut store) = open("duree");
    let mut next = 0;
    let mut measure = |label: &str, grouped: bool| {
        let mut times: Vec<f64> = (0..20)
            .map(|_| {
                let items: Vec<_> = (next..next + 64).map(|n| phrase("A", n)).collect();
                next += 64;
                let start = Instant::now();
                if grouped {
                    assert_eq!(write(&mut store, items).saved.len(), 64);
                } else {
                    for item in &items {
                        store.record_final(item).unwrap();
                    }
                }
                start.elapsed().as_secs_f64() * 1000.
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!(
            "{label} : médiane {:.1} ms, max {:.1} ms",
            times[10], times[19]
        );
    };
    measure("64 transactions", false);
    measure("un lot de 64", true);
    measure("64 transactions", false);
    measure("un lot de 64", true);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
