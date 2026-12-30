//! C13 · Horloge de séance et incidents relus en base.
use super::{Erasure, Store};
use crate::capture::journal::{Entry, Incident, Kind};
use crate::speech::Final;
use zveno_core::{RevisionNumber, Segment, SegmentId, SessionId, Stability, Track};

fn a() -> SessionId {
    SessionId::new("A").unwrap()
}

fn phrase(id: &str, start_ms: u64) -> Final {
    Final {
        session: a(),
        segment: Segment {
            id: SegmentId::new(id).unwrap(),
            revision: RevisionNumber::FIRST,
            track: Track::Microphone,
            start_ms,
            stability: Stability::Final,
            text: format!("Repère {id}"),
        },
        end_ms: start_ms + 1_000,
    }
}

fn incident(kind: Kind, track: Option<Track>, start_ms: u64, end_ms: Option<u64>) -> Entry {
    let cause = "Cause fictive".into();
    Entry::Incident(
        a(),
        Incident {
            kind,
            track,
            start_ms,
            end_ms,
            cause,
        },
    )
}

fn open(name: &str) -> (std::path::PathBuf, Store) {
    let dir = std::env::temp_dir().join(format!("zveno-c13-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut store, _) = Store::open(&dir).unwrap();
    store.begin_session(&a(), 1_000_000).unwrap();
    (dir, store)
}

fn seen(store: &Store) -> Vec<(Kind, u64, Option<u64>)> {
    let items = store.incidents(&a()).unwrap();
    items
        .iter()
        .map(|i| (i.kind, i.start_ms, i.end_ms))
        .collect()
}

#[test]
fn deux_enregistrements_puis_un_plantage_sans_recouvrement() {
    let (dir, mut store) = open("horloge");
    // La note existe depuis dix minutes : la première capture commence tout de même à zéro.
    assert_eq!(store.resume_session(&a(), 1_600_000).unwrap(), 0);
    let first = [
        Entry::Resumed(a(), 0),
        incident(Kind::Stop, None, 20_000, None),
    ];
    let written = store.record_voice(vec![phrase("un", 5_000)], &first);
    assert!(written.failed.is_none());
    assert_eq!(seen(&store), [(Kind::Stop, 20_000, None)]);

    // Reprise deux minutes après le début : même séance, temps réel écoulé.
    assert_eq!(store.resume_session(&a(), 1_720_000).unwrap(), 120_000);
    store.record_voice(
        vec![phrase("deux", 121_000)],
        &[Entry::Resumed(a(), 120_300)],
    );
    assert_eq!(seen(&store), [(Kind::Stop, 20_000, Some(120_300))]);

    // Le carnet meurt sans rien noter. À la reprise, le trou devient explicite.
    drop(store);
    let (mut store, _) = Store::open(&dir).unwrap();
    assert_eq!(store.resume_session(&a(), 1_900_000).unwrap(), 300_000);
    store.record_voice(
        vec![phrase("trois", 301_000)],
        &[Entry::Resumed(a(), 300_000)],
    );
    let expected = [
        (Kind::Stop, 20_000, Some(120_300)),
        (Kind::Unexpected, 122_000, Some(300_000)),
    ];
    assert_eq!(seen(&store), expected);
    let starts: Vec<_> = store
        .timeline(&a())
        .unwrap()
        .iter()
        .map(|p| p.segment.start_ms)
        .collect();
    assert_eq!(starts, [5_000, 121_000, 301_000]);

    // Horloge système reculée : jamais avant le dernier passage.
    assert_eq!(store.resume_session(&a(), 0).unwrap(), 302_000);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn seance_anterieure_reprise_apres_ses_passages() {
    let (dir, mut store) = open("ancienne");
    store.record_final(&phrase("ancien", 50_000)).unwrap();
    // Séance écrite avant l'horloge de capture.
    store
        .conn
        .execute_batch("DELETE FROM capture_events; DELETE FROM capture_clock")
        .unwrap();
    drop(store);
    let (mut store, _) = Store::open(&dir).unwrap();
    assert_eq!(store.timeline(&a()).unwrap().len(), 1);
    // Sans horloge enregistrée, partir de la création et ne pas crier au plantage.
    assert_eq!(store.resume_session(&a(), 1_200_000).unwrap(), 200_000);
    assert_eq!(seen(&store), [(Kind::Stop, 51_000, None)]);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejeu_sans_doublon_et_effacement() {
    let (dir, mut store) = open("purge");
    store.resume_session(&a(), 1_000_000).unwrap();
    let notes = [
        incident(Kind::Track, Some(Track::Microphone), 4_000, None),
        incident(Kind::Untranscribed, Some(Track::Output), 4_000, Some(6_000)),
        incident(Kind::Pause, None, 8_000, None),
        Entry::Resumed(a(), 9_000),
    ];
    for _ in 0..2 {
        assert!(store.record_voice(vec![], &notes).failed.is_none());
    }
    // La reprise ferme la piste comme la pause, sans toucher ce qui était déjà fini.
    let expected = [
        (Kind::Track, 4_000, Some(9_000)),
        (Kind::Untranscribed, 4_000, Some(6_000)),
        (Kind::Pause, 8_000, Some(9_000)),
    ];
    assert_eq!(seen(&store), expected);
    store.erase(&a(), Erasure::Verbatim, 1).unwrap();
    assert!(seen(&store).is_empty());
    // Un incident tardif ne revient pas après la purge.
    assert!(store.record_voice(vec![], &notes).failed.is_none());
    assert!(seen(&store).is_empty());
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Avant, un enfant lancé au mauvais moment gardait le carnet « déjà ouvert » après sa fermeture.
#[test]
fn verrou_rendu_malgre_un_descripteur_herite() {
    let (dir, store) = open("verrou");
    let inherited = store.directory.try_clone().unwrap();
    assert!(matches!(
        Store::open(&dir),
        Err(super::StoreError::DirectoryInUse)
    ));
    drop(store);
    drop(Store::open(&dir).unwrap());
    drop(inherited);
    std::fs::remove_dir_all(dir).unwrap();
}

/// C15 · Refus avant toute écriture, et droits hérités d'une ancienne version resserrés.
#[test]
fn base_remplacee_par_un_lien_refusee() {
    use std::os::unix::fs::PermissionsExt as _;
    let (dir, store) = open("lien");
    drop(store);
    let base = dir.join(super::DATABASE);
    std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o644)).unwrap();
    drop(Store::open(&dir).unwrap());
    let mode = std::fs::metadata(&base).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let other = dir.join("autre.sqlite3");
    std::fs::rename(&base, &other).unwrap();
    let before = std::fs::read(&other).unwrap();
    std::os::unix::fs::symlink(&other, &base).unwrap();
    assert!(matches!(
        Store::open(&dir),
        Err(super::StoreError::InsecureFile(_))
    ));
    assert_eq!(std::fs::read(&other).unwrap(), before);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Un lecteur étranger empêche de vider le journal : l'effacement le dit, l'ouverture suivante achève.
#[test]
fn effacement_incomplet_signale_puis_acheve() {
    let (dir, mut store) = open("residu");
    store.conn.execute_batch("PRAGMA busy_timeout=50").unwrap();
    store.record_final(&phrase("Sequoia", 1_000)).unwrap();
    let reader = rusqlite::Connection::open(dir.join(super::DATABASE)).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM segments;")
        .unwrap();
    let _: i64 = reader
        .query_row("SELECT count(*) FROM segments", [], |r| r.get(0))
        .unwrap();
    let removed = store.erase(&a(), Erasure::Session, 1).unwrap();
    assert!(removed.residue && removed.segments == 1);
    drop(store);
    drop(reader);
    drop(Store::open(&dir).unwrap());
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_file() {
            let bytes = std::fs::read(&path).unwrap();
            assert!(!bytes.windows(7).any(|w| w == b"Sequoia"), "{path:?}");
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}

/// C14 · Après réouverture : ancienne révision relue, rejeu sans effet, une seule entrée d'index.
#[test]
fn historique_a_la_demande_et_index_remplace() {
    use super::Filter;
    use zveno_core::{AuthorId, Block, BlockId, Change, Command, CommandId, Content};
    use zveno_core::{NoteDate, NoteId, Visibility};
    let (dir, store) = open("historique");
    drop(store);
    let note = NoteId::new("n").unwrap();
    let command = |n: u64, text: &str| {
        let content = Content {
            title: "Titre".into(),
            project: None,
            blocks: vec![Block {
                id: BlockId::new("b").unwrap(),
                text: text.into(),
                visibility: Visibility::Private,
            }],
        };
        let id = CommandId::new(format!("c{n}")).unwrap();
        let (session, note, author) = (a(), note.clone(), AuthorId::new("moi").unwrap());
        match RevisionNumber::new(n - 1) {
            None => Command::Create {
                id,
                session,
                note,
                date: NoteDate::new(0, 0, "UTC").unwrap(),
                author,
                content,
            },
            Some(parent) => Command::Edit {
                id,
                session,
                note,
                parent,
                author,
                content,
            },
        }
    };
    let texts = ["bouleau", "cerisier", "platane"];
    for (i, text) in texts.iter().enumerate() {
        // Rouvrir à chaque fois : l'entrée d'index vient alors de la base.
        let (mut store, mut book) = Store::open(&dir).unwrap();
        let Change::New(pending) = book.prepare(command(i as u64 + 1, text)).unwrap() else {
            panic!("déjà appliquée");
        };
        store.write(&pending).unwrap();
        book.confirm(pending).unwrap();
        for (k, text) in texts.iter().enumerate() {
            let hits = store.search(text, &Filter::default(), 10).unwrap();
            assert_eq!(hits.len(), usize::from(k == i), "{text}");
        }
        assert_eq!(store.search_index_len().unwrap(), 1);
    }
    let (store, book) = Store::open(&dir).unwrap();
    let old = book.revision(&note, RevisionNumber::FIRST).unwrap();
    assert_eq!(old.content().blocks[0].text, "bouleau");
    assert!(matches!(
        book.prepare(command(2, "cerisier")),
        Ok(Change::Replay(_))
    ));
    assert!(book.prepare(command(2, "autre")).is_err());
    drop((store, book));
    let (mut store, mut book) = Store::open(&dir).unwrap();
    let Change::New(pending) = book.prepare(command(4, "tilleul")).unwrap() else {
        panic!("déjà appliquée");
    };
    store.write(&pending).unwrap();
    book.confirm(pending).unwrap();
    assert_eq!(store.search_index_len().unwrap(), 1);
    assert!(
        store
            .search("platane", &Filter::default(), 10)
            .unwrap()
            .is_empty()
    );
    store.erase(&a(), Erasure::Session, 1).unwrap();
    assert_eq!(store.search_index_len().unwrap(), 0);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn passage_corrige_puis_supprime_sans_reste_dans_l_index() {
    use crate::storage::{ChangePassage, Filter};
    let (dir, mut store) = open("index-passages");
    for (i, id) in ["erable", "sapin", "cedre"].into_iter().enumerate() {
        store.record_final(&phrase(id, i as u64 * 10_000)).unwrap();
    }
    let found = |store: &Store, word: &str| {
        let hits = store.search(word, &Filter::default(), 10).unwrap();
        hits.len()
    };
    let change = |store: &mut Store, id: &str, expected: u64, text: Option<&str>| {
        store
            .change_passage(&ChangePassage {
                session: a(),
                id: SegmentId::new(id).unwrap(),
                expected: RevisionNumber::new(expected).unwrap(),
                text: text.map(Into::into),
            })
            .unwrap();
    };
    // Deux corrections : l'entrée retenue suit la dernière version.
    change(&mut store, "erable", 1, Some("bouleau"));
    change(&mut store, "erable", 2, Some("tilleul"));
    assert_eq!((found(&store, "bouleau"), found(&store, "tilleul")), (0, 1));
    let known = |store: &Store| -> i64 {
        store
            .conn
            .query_row(
                "SELECT count(*) FROM search_segments k JOIN search s ON s.rowid = k.entry
                 WHERE s.ref = k.segment AND s.session = k.session",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(known(&store), 3);
    change(&mut store, "sapin", 1, None);
    assert_eq!((found(&store, "sapin"), known(&store)), (0, 2));
    // Entrée perdue ou fausse : le texte supprimé quitte quand même l'index.
    store
        .conn
        .execute_batch("DELETE FROM search_segments WHERE segment='erable'")
        .unwrap();
    change(&mut store, "erable", 3, None);
    assert_eq!(found(&store, "tilleul"), 0);
    store
        .conn
        .execute_batch("UPDATE search_segments SET entry=entry+1000")
        .unwrap();
    change(&mut store, "cedre", 1, Some("chene"));
    assert_eq!((found(&store, "cedre"), found(&store, "chene")), (0, 1));
    store.rebuild_search_index().unwrap();
    assert_eq!((found(&store, "chene"), known(&store)), (1, 1));
    store.erase(&a(), Erasure::Verbatim, 1).unwrap();
    assert_eq!((store.search_index_len().unwrap(), known(&store)), (0, 0));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

/// Réunion fictive sans casque : le micro reprend trois phrases des participants.
#[test]
fn echo_du_micro_garde_en_base_mais_ecarte_des_lectures() {
    let dir = std::env::temp_dir().join(format!("zveno-echo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (mut store, _) = Store::open(&dir).unwrap();
    store.begin_session(&a(), 0).unwrap();
    let said = |id: &str, track, start_ms, text: &str| Final {
        session: a(),
        segment: Segment {
            id: SegmentId::new(id).unwrap(),
            revision: RevisionNumber::FIRST,
            track,
            start_ms,
            stability: Stability::Final,
            text: text.into(),
        },
        end_ms: start_ms + 4_000,
    };
    let (me, them) = (Track::Microphone, Track::Output);
    let items = vec![
        said("s1", them, 0, "On commence par le plan des stands."),
        said("m1", me, 100, "on commence par le plan des stands"),
        said("s2", them, 10_000, "Le traiteur a répondu hier soir."),
        said("m2", me, 10_100, "le traiteur a répondu hier soir"),
        said("s3", them, 20_000, "Il reste à choisir le menu de samedi."),
        said("m3", me, 20_100, "Il reste à choisir le menu de samedi"),
        said("m4", me, 26_000, "Je propose un menu froid, plus simple."),
    ];
    assert_eq!(store.record_voice(items, &[]).saved.len(), 7);
    let echoes = |store: &Store| -> Vec<String> {
        let rows = store.timeline(&a()).unwrap();
        assert_eq!(rows.len(), 7);
        let echo = rows.iter().filter(|p| p.echo);
        echo.map(|p| p.segment.id.as_str().to_owned()).collect()
    };
    assert_eq!(echoes(&store), ["m1", "m2", "m3"]);
    let read = store.recent_passages(&a(), 10).unwrap();
    assert_eq!(read.len(), 4);
    assert_eq!(read[3].1, "Je propose un menu froid, plus simple.");

    // Corriger un passage affirme que la personne l'a dit.
    store
        .change_passage(&super::ChangePassage {
            session: a(),
            id: SegmentId::new("m2").unwrap(),
            expected: RevisionNumber::FIRST,
            text: Some("Le traiteur a répondu hier soir.".into()),
        })
        .unwrap();
    assert_eq!(echoes(&store), ["m1", "m3"]);
    std::fs::remove_dir_all(dir).unwrap();
}
