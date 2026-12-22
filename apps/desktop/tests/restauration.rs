//! D04 · sauvegarde pendant l'écriture et restauration isolée. Données fictives.

mod common;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use carnet_core::{AuthorId, Draft, NoteId, RevisionNumber, SegmentId, SessionId};
use common::*;
use zveno::storage::{
    Ack, Erasure, Fingerprint, Inventory, Request, SCHEMA_VERSION, Saver, SendError, Store,
    StoreError, create_backup, stage_restore,
};

fn scratch(name: &str) -> PathBuf {
    common::scratch("d04", name)
}

fn text(book: &carnet_core::Notebook, session: &str) -> String {
    book.current(&NoteId::new(format!("note-{session}")).unwrap())
        .unwrap()
        .content()
        .blocks[0]
        .text
        .clone()
}

fn file_bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn contains(path: &Path, marker: &str) -> bool {
    file_bytes(path)
        .windows(marker.len())
        .any(|w| w == marker.as_bytes())
}

#[test]
fn copie_coherente_pendant_l_ecriture() {
    let dir = scratch("pendant");
    populate(&dir, &["A"]);
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    let stop = Arc::new(AtomicBool::new(false));

    // Thread d'écriture continu : une modification de la note toutes les millisecondes.
    let writer = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut draft = Draft::restored("MARQ-REV-A", RevisionNumber::new(2).unwrap());
            let mut sent = 0;
            while !stop.load(Ordering::Relaxed) {
                let seq = draft.edit(format!("{}x", draft.text()));
                match saver.send(Request::SaveDraft {
                    note: NoteId::new("note-A").unwrap(),
                    seq,
                    author: AuthorId::new("moi").unwrap(),
                    content: content(draft.text()),
                }) {
                    Ok(()) => sent += 1,
                    Err(SendError::Full(_)) => {}
                    Err(SendError::Stopped(_)) => panic!("thread arrêté"),
                }
                while let Ok(Ack::Draft { seq, result, .. }) = acks.try_recv() {
                    draft.acknowledge(seq, result);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let (store, book) = saver.close();
            (sent, store, book)
        })
    };

    let backups = scratch("pendant-copies");
    let mut lengths = Vec::new();
    for i in 0..5 {
        std::thread::sleep(Duration::from_millis(40));
        let dest = backups.join(format!("copie-{i}.sqlite3"));
        create_backup(&dir, &dest).unwrap();
        assert_eq!(
            std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Chaque copie s'ouvre comme une base du carnet et respecte ses règles.
        let check = scratch(&format!("pendant-ouverture-{i}"));
        std::fs::create_dir(&check).unwrap();
        std::fs::set_permissions(&check, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::copy(&dest, check.join("carnet.sqlite3")).unwrap();
        let (store, book) = Store::open(&check).unwrap();
        store.integrity_check().unwrap();
        lengths.push(text(&book, "A").len());
    }
    stop.store(true, Ordering::Relaxed);
    let (sent, _, _) = writer.join().unwrap();
    assert!(sent > 50, "écritures concurrentes : {sent}");
    assert!(
        lengths.windows(2).all(|w| w[0] <= w[1]),
        "copies successives : {lengths:?}"
    );
    assert!(
        lengths.last() > lengths.first(),
        "les copies suivent l'écriture : {lengths:?}"
    );
    eprintln!("D04 · {sent} écritures pendant 5 copies, longueurs {lengths:?}");
}

#[test]
fn restaurer_une_copie_valide_apres_information() {
    let dir = scratch("valide");
    populate(&dir, &["A", "B"]);
    let backup = scratch("valide-copies").join("copie.sqlite3");
    create_backup(&dir, &backup).unwrap();

    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    assert_eq!(
        apply(&saver, &acks, edit("A", "e-apres", 2, "MARQ-APRES-A")),
        Ok(3)
    );
    let (store, _) = saver.close();

    let staged = stage_restore(&dir, &backup).unwrap();
    let report = staged.report();
    assert_eq!(
        (report.backup_schema, report.sessions, report.notes),
        (SCHEMA_VERSION, 2, 2)
    );
    assert!(report.erasures_replayed.is_empty());
    assert!(report.unfinished_sessions.is_empty());

    let (store, book, replaced) = staged.commit(store, T0 + 5 * DAY).unwrap();
    assert!(matches!(Store::open(&dir), Err(StoreError::DirectoryInUse)));
    assert_eq!(
        text(&book, "A"),
        "MARQ-REV-A",
        "retour à l'état de la copie"
    );
    store.integrity_check().unwrap();
    assert!(!dir.join("restauration").exists());
    // L'ancienne base active reste sur le disque : copie à purger manuellement.
    assert_eq!(
        std::fs::metadata(&replaced).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(contains(&replaced, "MARQ-APRES-A"));
}

#[test]
fn un_lecteur_du_wal_interdit_le_remplacement() {
    let dir = scratch("lecteur-wal");
    populate(&dir, &["A"]);
    let backup = scratch("lecteur-wal-copies").join("copie.sqlite3");
    create_backup(&dir, &backup).unwrap();
    let (mut store, _) = Store::open(&dir).unwrap();
    let staged = stage_restore(&dir, &backup).unwrap();
    store.set_preference("etat", "avant").unwrap();
    let reader = rusqlite::Connection::open_with_flags(
        dir.join("carnet.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    reader
        .execute_batch("BEGIN; SELECT * FROM preferences")
        .unwrap();
    store.set_preference("etat", "après").unwrap();
    let result = staged.commit(store, T0);
    assert!(
        matches!(result, Err(StoreError::CheckpointBusy)),
        "checkpoint occupé ignoré"
    );
    assert!(!dir.join(format!("remplacee-{T0}.sqlite3")).exists());
    assert!(dir.join("carnet.sqlite3-wal").exists());
    drop(reader);
    let (store, _) = Store::open(&dir).unwrap();
    assert_eq!(store.preference("etat").unwrap().as_deref(), Some("après"));
    store.integrity_check().unwrap();
}

#[test]
fn ancienne_interruption_ne_cree_pas_un_carnet_vide() {
    let dir = scratch("ancienne-coupure");
    populate(&dir, &["A"]);
    let path = dir.join("carnet.sqlite3");
    let old = dir.join(format!("remplacee-{T0}.sqlite3"));
    // État laissé par l'ancien protocole entre les deux renommages.
    std::fs::rename(&path, &old).unwrap();
    assert!(
        Store::open(&dir).is_err(),
        "aucune preuve de la version à choisir"
    );
    assert!(!path.exists());
    assert!(contains(&old, "MARQ-REV-A"));
}

#[test]
fn chaque_preparation_conserve_la_copie_annoncee() {
    let dir = scratch("deux-rapports");
    populate(&dir, &["A"]);
    let other = scratch("deux-rapports-autre");
    populate(&other, &["B", "C"]);
    let copies = scratch("deux-rapports-copies");
    let (a, b) = (copies.join("a.sqlite3"), copies.join("b.sqlite3"));
    create_backup(&dir, &a).unwrap();
    create_backup(&other, &b).unwrap();
    let first = stage_restore(&dir, &a).unwrap();
    let second = stage_restore(&dir, &b).unwrap();
    assert_eq!(first.report().notes, 1);
    assert_eq!(second.report().notes, 2);
    let (active, _) = Store::open(&dir).unwrap();
    let (_, book, _) = first.commit(active, T0).unwrap();
    assert_eq!(book.notes().count(), 1);
    assert_eq!(text(&book, "A"), "MARQ-REV-A");
    second.abandon();
    assert!(!dir.join("restauration").exists());
}

#[test]
fn une_archive_homonyme_n_est_jamais_ecrasee() {
    let dir = scratch("archive-homonyme");
    populate(&dir, &["A"]);
    let backup = scratch("archive-homonyme-copies").join("copie.sqlite3");
    create_backup(&dir, &backup).unwrap();
    let archive = dir.join(format!("remplacee-{T0}.sqlite3"));
    std::fs::write(&archive, "archive précédente").unwrap();
    let (mut active, _) = Store::open(&dir).unwrap();
    active.set_preference("etat", "à conserver").unwrap();
    let staged = stage_restore(&dir, &backup).unwrap();
    assert!(matches!(
        staged.commit(active, T0),
        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::AlreadyExists
    ));
    assert_eq!(
        std::fs::read_to_string(archive).unwrap(),
        "archive précédente"
    );
    let (store, _) = Store::open(&dir).unwrap();
    assert_eq!(
        store.preference("etat").unwrap().as_deref(),
        Some("à conserver")
    );
}

#[test]
fn la_restauration_exige_le_verrou_du_dossier_cible() {
    let dir = scratch("verrou");
    populate(&dir, &["A"]);
    let backup = scratch("verrou-copies").join("copie.sqlite3");
    create_backup(&dir, &backup).unwrap();
    let (active, _) = Store::open(&dir).unwrap();
    let (other, _) = Store::open(&scratch("autre-dossier")).unwrap();
    let staged = stage_restore(&dir, &backup).unwrap();
    assert!(matches!(
        staged.commit(other, T0),
        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidInput
    ));
    assert!(!dir.join(format!("remplacee-{T0}.sqlite3")).exists());
    active.integrity_check().unwrap();
}

#[test]
fn une_copie_corrompue_ne_touche_pas_la_base_active() {
    let dir = scratch("corrompue");
    populate(&dir, &["A"]);
    let copies = scratch("corrompue-copies");
    let good = copies.join("copie.sqlite3");
    create_backup(&dir, &good).unwrap();
    let (store, _) = Store::open(&dir).unwrap();
    drop(store);
    let before = file_bytes(&dir.join("carnet.sqlite3"));

    let mut cases: Vec<(&str, Vec<u8>)> = Vec::new();
    let mut bytes = file_bytes(&good);
    let middle = bytes.len() / 2;
    bytes[middle..middle + 512].fill(0xA5);
    cases.push(("pages écrasées", bytes));
    let bytes = file_bytes(&good);
    cases.push(("tronquée", bytes[..bytes.len() / 3].to_vec()));
    cases.push(("vide", Vec::new()));
    cases.push(("texte", b"pas une base sqlite".to_vec()));
    let manifest = std::fs::read(copies.join("copie.sqlite3.empreinte")).unwrap();
    for (name, bytes) in cases {
        let path = copies.join(format!("{name}.sqlite3"));
        std::fs::write(&path, bytes).unwrap();
        // Copie abîmée après coup : l'empreinte d'origine l'accompagne.
        std::fs::write(copies.join(format!("{name}.sqlite3.empreinte")), &manifest).unwrap();
        let err = stage_restore(&dir, &path).err();
        assert!(err.is_some(), "{name} acceptée");
        assert!(
            !dir.join("restauration").exists(),
            "{name} : travail non nettoyé"
        );
    }

    // Sans empreinte, un contenu abîmé hors structure n'est pas détecté par SQLite :
    // la restauration reste possible mais le rapport le signale.
    let mut bytes = file_bytes(&good);
    let at = bytes
        .windows(10)
        .position(|w| w == b"MARQ-REV-A")
        .expect("marqueur dans la copie");
    bytes[at..at + 4].copy_from_slice(b"ABIM");
    let unsigned = copies.join("sans-empreinte.sqlite3");
    std::fs::write(&unsigned, &bytes).unwrap();
    let staged = stage_restore(&dir, &unsigned).unwrap();
    assert_eq!(staged.report().fingerprint, Fingerprint::Missing);
    staged.abandon();
    std::fs::write(copies.join("sans-empreinte.sqlite3.empreinte"), &manifest).unwrap();
    assert!(matches!(
        stage_restore(&dir, &unsigned),
        Err(StoreError::Corrupt(_))
    ));

    // Version future : refusée avant copie.
    let future = copies.join("future.sqlite3");
    std::fs::copy(&good, &future).unwrap();
    // Sans empreinte : le refus doit venir du contrôle de version.
    rusqlite::Connection::open(&future)
        .unwrap()
        .execute_batch("PRAGMA user_version = 99")
        .unwrap();
    assert!(matches!(
        stage_restore(&dir, &future),
        Err(StoreError::NewerSchema(99))
    ));

    let (store, book) = Store::open(&dir).unwrap();
    assert_eq!(text(&book, "A"), "MARQ-REV-A");
    store.integrity_check().unwrap();
    drop(store);
    assert_eq!(file_bytes(&dir.join("carnet.sqlite3")).len(), before.len());
}

#[test]
fn les_suppressions_posterieures_a_la_copie_sont_rejouees() {
    let dir = scratch("posterieures");
    populate(&dir, &["A", "B", "C"]);
    let backup = scratch("posterieures-copies").join("copie.sqlite3");
    create_backup(&dir, &backup).unwrap();

    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    erase(&saver, &acks, "A", Erasure::Session).unwrap();
    erase(&saver, &acks, "B", Erasure::Verbatim).unwrap();
    let (mut store, _) = saver.close();

    let staged = stage_restore(&dir, &backup).unwrap();
    assert_eq!(
        staged.report().erasures_replayed,
        vec![
            (SessionId::new("A").unwrap(), Erasure::Session),
            (SessionId::new("B").unwrap(), Erasure::Verbatim),
        ]
    );
    // Suppression faite entre la préparation et le remplacement : rejouée aussi.
    store
        .erase(
            &SessionId::new("C").unwrap(),
            Erasure::Session,
            T0 + 3 * DAY,
        )
        .unwrap();

    let (store, book, replaced) = staged.commit(store, T0 + 4 * DAY).unwrap();
    for s in ["A", "C"] {
        assert_eq!(
            store.inventory(&SessionId::new(s).unwrap()).unwrap(),
            Inventory::default()
        );
        assert!(book.is_erased(&SessionId::new(s).unwrap()));
    }
    let b = store.inventory(&SessionId::new("B").unwrap()).unwrap();
    assert_eq!((b.notes, b.segments), (1, 0));
    assert!(!contains(&dir.join("carnet.sqlite3"), "MARQ-NOTE-A"));
    assert!(!contains(&dir.join("carnet.sqlite3"), "MARQ-SEG-B"));

    // Limite documentée : la copie elle-même garde les données effacées depuis.
    assert!(contains(&backup, "MARQ-NOTE-A"));
    assert!(contains(&backup, "MARQ-SEG-B"));
    assert!(!contains(&replaced, "MARQ-NOTE-A"));
}

#[test]
fn copie_en_version_1_migree_et_seances_ouvertes_signalees() {
    let dir = scratch("v1");
    populate(&dir, &["A"]);
    let v1 = scratch("v1-copies").join("v1.sqlite3");
    std::fs::create_dir_all(v1.parent().unwrap()).unwrap();
    let conn = rusqlite::Connection::open(&v1).unwrap();
    conn.execute_batch(include_str!("../src/storage/migrations/001_notes.sql"))
        .unwrap();
    conn.execute_batch(
        "PRAGMA user_version = 1;
         INSERT INTO sessions VALUES ('ouverte', 1797529200000, NULL);
         INSERT INTO notes VALUES ('note-ouverte', 'ouverte', 1797529200000, 60, 'Europe/Paris');
         INSERT INTO revisions VALUES ('note-ouverte', 1, NULL, 'moi', 'c-o', 'Ancienne', NULL);
         INSERT INTO blocks VALUES ('note-ouverte', 1, 0, 'b1', 'Écrit en v1', 'shareable');",
    )
    .unwrap();
    drop(conn);
    let (store, _) = Store::open(&dir).unwrap();

    let staged = stage_restore(&dir, &v1).unwrap();
    assert_eq!(staged.report().backup_schema, 1);
    assert_eq!(
        staged.report().unfinished_sessions,
        vec![SessionId::new("ouverte").unwrap()],
        "séance ouverte signalée, rien n'est relancé"
    );
    let (store, book, _) = staged.commit(store, T0).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(text(&book, "ouverte"), "Écrit en v1");
    assert!(
        store
            .load_transcript(&SessionId::new("ouverte").unwrap())
            .unwrap()
            .current(&SegmentId::new("S1").unwrap())
            .is_none()
    );
}

#[test]
fn abandonner_la_restauration_laisse_la_base_active() {
    let dir = scratch("abandon");
    populate(&dir, &["A"]);
    let backup = scratch("abandon-copies").join("copie.sqlite3");
    create_backup(&dir, &backup).unwrap();
    // Une copie existante n'est jamais écrasée.
    assert!(matches!(
        create_backup(&dir, &backup),
        Err(StoreError::Io(_))
    ));

    let staged = stage_restore(&dir, &backup).unwrap();
    assert!(dir.join("restauration").exists());
    staged.abandon();
    assert!(!dir.join("restauration").exists());
    let (_, book) = Store::open(&dir).unwrap();
    assert_eq!(text(&book, "A"), "MARQ-REV-A");
}

#[test]
fn passage_corrige_puis_retire_meme_sur_une_ancienne_copie() {
    use zveno::storage::{ChangePassage, Filter};
    let dir = scratch("passages");
    populate(&dir, &["A", "B"]);
    let backup = scratch("copie-passages").join("copie.sqlite3");
    create_backup(&dir, &backup).unwrap();
    let (mut store, _) = Store::open(&dir).unwrap();
    let session = sid("A");
    let mut s = segment("A");
    let mut change = ChangePassage {
        session: session.clone(),
        id: s.id.clone(),
        expected: s.revision,
        text: Some("Contenu corrigé".into()),
    };
    store.change_passage(&change).unwrap();
    assert!(matches!(
        store.change_passage(&change),
        Err(StoreError::StalePassage)
    ));
    store.record_segment(&session, &s).unwrap();
    s.stability = carnet_core::Stability::Hypothesis;
    s.revision = RevisionNumber::new(3).unwrap();
    assert!(matches!(
        store.record_segment(&session, &s),
        Err(StoreError::StalePassage)
    ));
    let rows = store.timeline(&session).unwrap();
    assert!(rows[0].corrected);
    assert_eq!(rows[0].segment.text, "Contenu corrigé");
    assert!(
        store
            .search("MARQ-SEG-A", &Filter::default(), 10)
            .unwrap()
            .is_empty()
    );
    let staged = stage_restore(&dir, &backup).unwrap();
    change.expected = rows[0].segment.revision;
    change.text = None;
    store.change_passage(&change).unwrap();
    assert!(!raw_contains(&dir, "MARQ-SEG-A"));
    assert!(!raw_contains(&dir, "Contenu corrigé"));
    let (mut restored, _, _) = staged.commit(store, T0 + DAY).unwrap();
    assert_eq!(restored.timeline(&session).unwrap().len(), 0);
    assert_eq!(restored.inventory(&session).unwrap().proposals, 1);
    assert_eq!(restored.timeline(&sid("B")).unwrap().len(), 1);
    assert!(restored.save_proposal(&from_segment("A")).is_err());
    assert!(restored.record_segment(&session, &segment("A")).is_err());
    assert!(
        restored
            .search("MARQ-SEG-A", &Filter::default(), 10)
            .unwrap()
            .is_empty()
    );
}
