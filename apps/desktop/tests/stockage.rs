//! N02 · sauvegarde SQLite et reprise. Données fictives, base dans le répertoire temporaire de Cargo.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command as Process, Stdio};
use std::time::{Duration, Instant};

use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, Draft, NoteDate, NoteId, Notebook,
    RevisionNumber, SaveStatus, SessionId, Visibility,
};
use zveno::storage::{
    Ack, Acks, Filter, Request, SCHEMA_VERSION, Saver, SendError, Store, StoreError,
};

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("n02")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    dir
}

fn content(text: &str) -> Content {
    Content {
        title: "Point PDF".into(),
        project: None,
        blocks: vec![Block {
            id: BlockId::new("b1").unwrap(),
            text: text.into(),
            visibility: Visibility::Shareable,
        }],
    }
}

fn create(command: &str, session: &str, note: &str, text: &str) -> Command {
    Command::Create {
        id: CommandId::new(command).unwrap(),
        session: SessionId::new(session).unwrap(),
        note: NoteId::new(note).unwrap(),
        date: NoteDate::new(1_797_529_200_000, 60, "Europe/Paris").unwrap(),
        author: AuthorId::new("moi").unwrap(),
        content: content(text),
    }
}

fn edit(command: &str, note: &str, parent: u64, text: &str) -> Command {
    Command::Edit {
        id: CommandId::new(command).unwrap(),
        session: SessionId::new("seance-1").unwrap(),
        note: NoteId::new(note).unwrap(),
        parent: RevisionNumber::new(parent).unwrap(),
        author: AuthorId::new("moi").unwrap(),
        content: content(text),
    }
}

fn text(book: &Notebook, note: &str) -> String {
    book.current(&NoteId::new(note).unwrap())
        .unwrap()
        .content()
        .blocks[0]
        .text
        .clone()
}

fn apply(saver: &Saver, acks: &Acks, command: Command) -> Result<u64, String> {
    saver.send(Request::Apply(command)).map_err(|_| "arrêté")?;
    match acks.recv_timeout(Duration::from_secs(10)).unwrap() {
        Ack::Command { result, .. } => result.map(|applied| applied.revision.get()),
        other => panic!("accusé inattendu {other:?}"),
    }
}

#[test]
fn base_neuve_privee_puis_reouverture_sans_rejouer_la_migration() {
    let dir = scratch("neuve");

    let (store, book) = Store::open(&dir).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(
        book.notes_in(&SessionId::new("seance-1").unwrap()).count(),
        0
    );
    let mode = |path: PathBuf| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(dir.clone()), 0o700);
    assert_eq!(mode(dir.join("carnet.sqlite3")), 0o600);
    drop(store);

    let (store, _) = Store::open(&dir).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    store.integrity_check().unwrap();
}

#[test]
fn un_seul_ecrivain_par_dossier_sans_bus() {
    let dir = scratch("instance");
    let (first, _) = Store::open(&dir).unwrap();
    let alias = dir.with_file_name("instance-alias");
    let _ = std::fs::remove_file(&alias);
    std::os::unix::fs::symlink(&dir, &alias).unwrap();
    assert!(matches!(
        Store::open(&alias),
        Err(StoreError::DirectoryInUse)
    ));
    // Une relance du binaire doit s'arrêter avant toute initialisation graphique,
    // même si le bus de session n'est pas joignable.
    let second = Process::new(env!("CARGO_BIN_EXE_zveno"))
        .arg("--dossier")
        .arg(&alias)
        .env("LC_ALL", "fr_FR.UTF-8")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/dev/null")
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("WAYLAND_SOCKET")
        .output()
        .unwrap();
    assert_eq!(second.status.code(), Some(1));
    let message = String::from_utf8_lossy(&second.stderr);
    assert!(message.contains("déjà ouvert sur ce dossier"), "{message}");
    let (other, _) = Store::open(&scratch("autre-instance")).unwrap();
    other.integrity_check().unwrap();
    drop(first);
    Store::open(&alias).unwrap().0.integrity_check().unwrap();
    std::fs::remove_file(alias).unwrap();
}

#[test]
fn une_base_d_une_version_future_ou_un_repertoire_partage_sont_refuses() {
    let dir = scratch("futur");
    drop(Store::open(&dir).unwrap());
    let conn = rusqlite::Connection::open(dir.join("carnet.sqlite3")).unwrap();
    conn.execute_batch("PRAGMA user_version = 99").unwrap();
    drop(conn);
    assert!(matches!(
        Store::open(&dir),
        Err(StoreError::NewerSchema(99))
    ));

    let shared = scratch("partage");
    std::fs::create_dir(&shared).unwrap();
    std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o755)).unwrap();
    let probe = shared.join(".owner-check");
    std::fs::write(&probe, "témoin").unwrap();
    assert!(matches!(
        Store::open(&shared),
        Err(StoreError::InsecureDirectory(_))
    ));
    assert_eq!(std::fs::read_to_string(probe).unwrap(), "témoin");
    assert!(!shared.join("carnet.sqlite3").exists());
}

#[test]
fn les_revisions_et_les_rejeux_survivent_a_la_reouverture() {
    let dir = scratch("reouverture");
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    assert_eq!(
        apply(&saver, &acks, create("c-a", "seance-1", "note-a", "A1")),
        Ok(1)
    );
    assert_eq!(
        apply(&saver, &acks, create("c-b", "seance-1", "note-b", "B1")),
        Ok(1)
    );
    assert_eq!(apply(&saver, &acks, edit("e-1", "note-a", 1, "A2")), Ok(2));
    drop(saver.close());

    let (store, book) = Store::open(&dir).unwrap();
    assert_eq!(text(&book, "note-a"), "A2");
    assert_eq!(text(&book, "note-b"), "B1");
    let old = book
        .revision(&NoteId::new("note-a").unwrap(), RevisionNumber::FIRST)
        .unwrap();
    assert_eq!(old.content().blocks[0].text, "A1");
    assert_eq!(
        book.date(&NoteId::new("note-a").unwrap()).unwrap().zone(),
        "Europe/Paris"
    );

    // Une commande déjà écrite avant l'arrêt reste sans effet.
    let (saver, acks) = Saver::spawn(store, book, || {});
    assert_eq!(apply(&saver, &acks, edit("e-1", "note-a", 1, "A2")), Ok(2));
    let stale = apply(&saver, &acks, edit("e-2", "note-a", 1, "A-vieux")).unwrap_err();
    assert!(stale.contains("StaleRevision"), "{stale}");
    let (_, book) = saver.close();
    assert_eq!(
        book.current(&NoteId::new("note-a").unwrap())
            .unwrap()
            .number()
            .get(),
        2
    );
}

#[test]
fn disque_plein_sans_faux_succes_puis_reprise_de_l_ecriture() {
    let dir = scratch("plein");
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    apply(&saver, &acks, create("c-a", "seance-1", "note-a", "court")).unwrap();
    let (store, book) = saver.close();

    store.limit_size_to_current(2).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    let mut draft = Draft::restored("court", RevisionNumber::FIRST);
    let big = "PDF — mémoire. ".repeat(40_000);
    let seq = draft.edit(big.clone());
    saver
        .send(Request::SaveDraft {
            note: NoteId::new("note-a").unwrap(),
            seq,
            author: AuthorId::new("moi").unwrap(),
            content: content(&big),
        })
        .map_err(|_| ())
        .unwrap();
    let Ack::Draft {
        seq: acked, result, ..
    } = acks.recv_timeout(Duration::from_secs(10)).unwrap()
    else {
        panic!("accusé de brouillon attendu");
    };
    let message = result.clone().unwrap_err();
    assert!(message.contains("disque plein"), "{message}");
    draft.acknowledge(acked, result.map_err(|err| err.to_string()));
    assert!(matches!(draft.status(), SaveStatus::Failed(_)));
    assert_eq!(draft.text(), big, "le texte affiché est conservé");

    let (store, book) = saver.close();
    assert_eq!(text(&book, "note-a"), "court");
    store.integrity_check().unwrap();
    drop(store);
    let (store, book) = Store::open(&dir).unwrap();
    assert_eq!(text(&book, "note-a"), "court", "aucune écriture partielle");

    // Place libérée : le même brouillon passe avec un nouveau numéro.
    let (saver, acks) = Saver::spawn(store, book, || {});
    let (seq, pending) = {
        let retry = draft.edit(big.clone());
        (retry, draft.text().to_owned())
    };
    saver
        .send(Request::SaveDraft {
            note: NoteId::new("note-a").unwrap(),
            seq,
            author: AuthorId::new("moi").unwrap(),
            content: content(&pending),
        })
        .map_err(|_| ())
        .unwrap();
    let Ack::Draft { seq, result, .. } = acks.recv_timeout(Duration::from_secs(10)).unwrap() else {
        panic!("accusé de brouillon attendu");
    };
    draft.acknowledge(seq, result);
    assert_eq!(
        draft.status(),
        SaveStatus::Saved(RevisionNumber::new(2).unwrap())
    );
    let (_, book) = saver.close();
    assert_eq!(text(&book, "note-a"), big);
}

#[test]
fn accuses_reels_du_thread_d_ecriture_sans_regression_du_champ() {
    let dir = scratch("accuses");
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    apply(&saver, &acks, create("c-a", "seance-1", "note-a", "")).unwrap();

    let mut draft = Draft::restored("", RevisionNumber::FIRST);
    let note = NoteId::new("note-a").unwrap();
    let send = |seq, text: &str| {
        saver
            .send(Request::SaveDraft {
                note: note.clone(),
                seq,
                author: AuthorId::new("moi").unwrap(),
                content: content(text),
            })
            .map_err(|_| ())
            .unwrap();
    };
    for i in 1..=7 {
        let seq = draft.edit(format!("v{i}"));
        send(seq, draft.text());
    }
    let eight = draft.edit("v8");
    // L'accusé de 7 (ou d'un état antérieur) arrive après la saisie de 8, avant son envoi.
    loop {
        let Ack::Draft { seq, result, .. } = acks.recv_timeout(Duration::from_secs(10)).unwrap()
        else {
            panic!()
        };
        draft.acknowledge(seq, result);
        assert_eq!(draft.text(), "v8");
        assert_eq!(draft.status(), SaveStatus::Modified);
        if seq.get() == 7 {
            break;
        }
    }
    send(eight, "v8");
    let Ack::Draft { seq, result, .. } = acks.recv_timeout(Duration::from_secs(10)).unwrap() else {
        panic!()
    };
    draft.acknowledge(seq, result);
    assert!(matches!(draft.status(), SaveStatus::Saved(_)));
    let (store, book) = saver.close();
    assert_eq!(text(&book, "note-a"), "v8");
    assert_eq!(store.unfinished_sessions().unwrap().len(), 1);
}

/// Mesure : `cargo test --release --test stockage latence_d_un_brouillon -- --ignored --nocapture`.
/// Disque réel, un brouillon de 5 Ko demandé juste derrière un lot de 64 segments.
#[test]
#[ignore]
fn latence_d_un_brouillon_derriere_un_lot() {
    use carnet_core::{Segment, SegmentId, Stability, Track};
    let dir = scratch("latence-lot");
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    apply(&saver, &acks, create("c-a", "seance-1", "note-a", "")).unwrap();
    let mut draft = Draft::restored("", RevisionNumber::FIRST);
    let mut id = 0_u64;
    for batch in [0_u64, 1, 64] {
        let mut times = Vec::new();
        for i in 0..20 {
            let items = (0..batch)
                .map(|_| {
                    id += 1;
                    zveno::speech::Final {
                        session: SessionId::new("seance-1").unwrap(),
                        segment: Segment {
                            id: SegmentId::new(format!("micro-{id}")).unwrap(),
                            revision: RevisionNumber::FIRST,
                            track: Track::Microphone,
                            start_ms: id * 1000,
                            stability: Stability::Final,
                            text: "Une phrase fictive de longueur ordinaire.".into(),
                        },
                        end_ms: id * 1000 + 500,
                    }
                })
                .collect::<Vec<_>>();
            let seq = draft.edit(format!("{batch}-{i} {}", "texte ".repeat(800)));
            let start = Instant::now();
            let (reply, written) = std::sync::mpsc::sync_channel(1);
            if batch > 0 {
                assert!(
                    saver
                        .send(Request::Voice {
                            items,
                            notes: vec![],
                            reply
                        })
                        .is_ok()
                );
            }
            let request = Request::SaveDraft {
                note: NoteId::new("note-a").unwrap(),
                seq,
                author: AuthorId::new("moi").unwrap(),
                content: content(draft.text()),
            };
            assert!(saver.send(request).is_ok());
            let Ack::Draft { seq, result, .. } =
                acks.recv_timeout(Duration::from_secs(10)).unwrap()
            else {
                panic!()
            };
            times.push(start.elapsed().as_secs_f64() * 1000.);
            draft.acknowledge(seq, result);
            if batch > 0 {
                assert_eq!(written.recv().unwrap().saved.len() as u64, batch);
            }
        }
        times.sort_by(f64::total_cmp);
        println!(
            "brouillon derrière {batch} segment(s) : médiane {:.1} ms, max {:.1} ms",
            times[10], times[19]
        );
    }
    drop(saver.close());
}

#[test]
fn seances_non_terminees_proposees_a_la_reprise() {
    let dir = scratch("seances");
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    apply(&saver, &acks, create("c-a", "seance-1", "note-a", "a")).unwrap();
    apply(&saver, &acks, create("c-b", "seance-2", "note-b", "b")).unwrap();
    let (mut store, _) = saver.close();
    store
        .end_session(&SessionId::new("seance-1").unwrap(), 1_797_532_800_000)
        .unwrap();
    drop(store);

    let (store, _) = Store::open(&dir).unwrap();
    let open: Vec<_> = store.unfinished_sessions().unwrap();
    assert_eq!(open, vec![SessionId::new("seance-2").unwrap()]);
}

const CHILD: &str = "N02_CHILD_DIR";
const KEYSTROKE: Duration = Duration::from_millis(10);

/// Processus enfant : tape un caractère toutes les 10 ms et sauvegarde chaque modification.
#[test]
fn enfant_saisie_continue() {
    let Some(dir) = std::env::var_os(CHILD) else {
        return;
    };
    let (store, book) = Store::open(&PathBuf::from(dir)).unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    apply(&saver, &acks, create("c-a", "seance-1", "note-a", "")).unwrap();
    let mut draft = Draft::restored("", RevisionNumber::FIRST);
    let mut out = std::io::stdout().lock();
    let start = Instant::now();
    // Borne de sécurité (environ 60 s) si le parent disparaît sans tuer l'enfant.
    for i in 1..=6_000usize {
        let mut typed = draft.text().to_owned();
        typed.push(char::from(b'a' + (i % 26) as u8));
        let seq = draft.edit(typed);
        saver
            .send(Request::SaveDraft {
                note: NoteId::new("note-a").unwrap(),
                seq,
                author: AuthorId::new("moi").unwrap(),
                content: content(draft.text()),
            })
            .map_err(|_| ())
            .unwrap();
        writeln!(out, "\ntyped {} {}", i, start.elapsed().as_micros()).unwrap();
        while let Ok(Ack::Draft { seq, result, .. }) = acks.try_recv() {
            draft.acknowledge(seq, result);
        }
        std::thread::sleep(KEYSTROKE);
    }
}

#[test]
fn arret_brutal_pendant_la_saisie_puis_reouverture() {
    let exe = std::env::current_exe().unwrap();
    let mut losses = Vec::new();
    for (run, kill_after) in [150u64, 400, 900, 1700, 3100].into_iter().enumerate() {
        let dir = scratch(&format!("arret-{run}"));
        let mut child = Process::new(&exe)
            .args([
                "--exact",
                "enfant_saisie_continue",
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
            let mut typed = Vec::new();
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let mut parts = match line.strip_prefix("typed ") {
                    Some(rest) => rest.split(' '),
                    None => continue,
                };
                if let (Some(Ok(number)), Some(Ok(at))) = (
                    parts.next().map(str::parse::<usize>),
                    parts.next().map(str::parse::<u64>),
                ) {
                    if typed.is_empty() {
                        let _ = started.send(());
                    }
                    typed.push((number, at));
                }
            }
            typed
        });
        // Le délai porte sur la saisie, pas sur le lancement du processus.
        first
            .recv_timeout(Duration::from_secs(30))
            .expect("première frappe");
        if run == 0 {
            // Pendant que le premier processus écrit, un dossier indépendant reste libre.
            Store::open(&scratch("independant"))
                .unwrap()
                .0
                .integrity_check()
                .unwrap();
            assert!(matches!(Store::open(&dir), Err(StoreError::DirectoryInUse)));
        }
        std::thread::sleep(Duration::from_millis(kill_after));
        child.kill().unwrap(); // SIGKILL
        child.wait().unwrap();
        let typed = reader.join().unwrap();
        let &(last, last_us) = typed.last().unwrap();

        let (store, book) = Store::open(&dir).expect("la base se rouvre après SIGKILL");
        store.integrity_check().unwrap();
        let saved = text(&book, "note-a").chars().count();
        assert!(saved <= last, "rien d'inventé : {saved} > {last}");
        // Majorant du temps de saisie perdu : de la première frappe non restaurée
        // jusqu'à une période après la dernière frappe observée.
        // Repérage par numéro : la sortie du lanceur de tests peut préfixer la première ligne.
        let lost_us = typed
            .iter()
            .find(|(number, _)| *number > saved)
            .map_or(0, |&(_, at)| last_us - at + KEYSTROKE.as_micros() as u64);
        losses.push((kill_after, last, last - saved, lost_us));
    }
    eprintln!("N02 · arrêt après (ms), frappes, perdues, perte majorée (µs) : {losses:?}");
    for (_, _, _, lost_us) in &losses {
        assert!(*lost_us < 2_000_000, "F05 : perte ≥ 2 s");
    }
}

#[test]
fn le_sqlite_integre_fournit_fts5_pour_la_recherche_future() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE VIRTUAL TABLE t USING fts5(texte);
         INSERT INTO t VALUES ('Import PDF en continu'), ('Seuil mémoire ouvert');",
    )
    .unwrap();
    let hit: String = conn
        .query_row("SELECT texte FROM t WHERE t MATCH 'pdf'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(hit, "Import PDF en continu");
    let version: String = conn
        .query_row("SELECT sqlite_version()", [], |row| row.get(0))
        .unwrap();
    eprintln!("N02 · SQLite {version}");
}

#[test]
fn file_pleine_signalee_sans_bloquer_et_brouillon_conserve() {
    let dir = scratch("file-pleine");
    let (store, book) = Store::open(&dir).unwrap();
    let (saver, acks) = Saver::with_capacity(store, book, 2, || {});
    apply(&saver, &acks, create("c-a", "seance-1", "note-a", "")).unwrap();

    // L'interface ne lit plus les accusés. Les places réservées finissent par s'épuiser.
    let mut draft = Draft::restored("", RevisionNumber::FIRST);
    let request = |seq, text: &str| Request::SaveDraft {
        note: NoteId::new("note-a").unwrap(),
        seq,
        author: AuthorId::new("moi").unwrap(),
        content: content(text),
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    let refused = loop {
        let seq = draft.edit(format!("{}x", draft.text()));
        let started = Instant::now();
        let result = saver.send(request(seq, draft.text()));
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "send ne bloque pas"
        );
        match result {
            Ok(()) => assert!(Instant::now() < deadline, "la file aurait dû se remplir"),
            Err(SendError::Full(_)) => break seq,
            Err(SendError::Stopped(_)) => panic!("thread arrêté"),
        }
    };
    assert_eq!(
        draft.pending().unwrap().0,
        refused,
        "le brouillon refusé reste à envoyer"
    );
    assert_eq!(draft.status(), SaveStatus::Modified);

    // L'interface vide les accusés : le dernier brouillon passe.
    let deadline = Instant::now() + Duration::from_secs(10);
    let resent = loop {
        while let Ok(Ack::Draft { seq, result, .. }) = acks.try_recv() {
            draft.acknowledge(seq, result);
        }
        let (seq, text) = draft.pending().unwrap();
        match saver.send(request(seq, text)) {
            Ok(()) => break seq,
            Err(SendError::Full(_)) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(err) => panic!("{err:?}"),
        }
    };
    loop {
        let Ack::Draft { seq, result, .. } = acks.recv_timeout(Duration::from_secs(10)).unwrap()
        else {
            panic!()
        };
        draft.acknowledge(seq, result);
        if seq == resent {
            break;
        }
    }
    assert!(matches!(draft.status(), SaveStatus::Saved(_)));
    let (_, book) = saver.close();
    assert_eq!(text(&book, "note-a"), draft.text());
}

#[test]
fn une_base_en_version_1_avec_des_notes_monte_en_version_2() {
    let dir = scratch("migration-v1");
    std::fs::create_dir(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let conn = rusqlite::Connection::open(dir.join("carnet.sqlite3")).unwrap();
    std::fs::set_permissions(
        dir.join("carnet.sqlite3"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    conn.execute_batch(include_str!("../src/storage/migrations/001_notes.sql"))
        .unwrap();
    conn.execute_batch(
        "PRAGMA user_version = 1;
         INSERT INTO sessions VALUES ('seance-1', 1797529200000, NULL);
         INSERT INTO notes VALUES ('note-a', 'seance-1', 1797529200000, 60, 'Europe/Paris');
         INSERT INTO revisions VALUES ('note-a', 1, NULL, 'moi', 'c-a', 'Point PDF', NULL);
         INSERT INTO blocks VALUES ('note-a', 1, 0, 'b1', 'Écrit en v1', 'shareable');",
    )
    .unwrap();
    drop(conn);

    let (store, book) = Store::open(&dir).unwrap();
    assert_eq!(store.schema_version().unwrap(), SCHEMA_VERSION);
    assert_eq!(text(&book, "note-a"), "Écrit en v1");
    // La migration 003 indexe aussi les notes déjà présentes.
    let hits = store.search("ecrit", &Filter::default(), 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].reference, "note-a");
    assert_eq!(
        store
            .inventory(&SessionId::new("seance-1").unwrap())
            .unwrap()
            .segments,
        0
    );
    store.integrity_check().unwrap();
}
