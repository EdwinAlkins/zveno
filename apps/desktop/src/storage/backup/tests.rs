//! Coupures contrôlées dans le processus de test uniquement.
use super::*;
use std::cell::RefCell;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

const CHILD: &str = "ZVENO_TEST_C03_DOSSIER";
const CRASH: i32 = 86;

thread_local! {
    static FAULT: RefCell<String> = const { RefCell::new(String::new()) };
}

pub(super) fn at_step(name: &str) -> Result<(), StoreError> {
    FAULT.with_borrow(|fault| {
        if fault == name {
            // Ni Drop de rusqlite, ni nettoyage des fichiers de travail.
            std::process::exit(CRASH);
        }
        if fault.strip_prefix("plein-") == Some(name) {
            return Err(io::Error::from_raw_os_error(libc::ENOSPC).into());
        }
        Ok(())
    })
}

fn scratch() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("carnet-c03-{}-{stamp}", std::process::id()));
    private_dir(&dir).unwrap();
    dir
}

fn session(name: &str) -> SessionId {
    SessionId::new(name).unwrap()
}

fn prepare(dir: &Path) -> PathBuf {
    let (mut store, _) = Store::open(dir).unwrap();
    for name in ["avant", "pendant", "gardee"] {
        store.begin_session(&session(name), 0).unwrap();
    }
    let backup = dir.join("sauvegarde.sqlite3");
    store.set_preference("version", "restaurée").unwrap();
    create_backup(dir, &backup).unwrap();
    store.set_preference("version", "initiale").unwrap();
    store.erase(&session("avant"), Erasure::Session, 1).unwrap();
    backup
}

#[test]
fn enfant_interrompu() {
    let Some(path) = std::env::var_os(CHILD) else {
        return;
    };
    let dir = Path::new(&path);
    FAULT.set(std::env::var("ZVENO_TEST_C03_ETAPE").unwrap());
    let (mut active, _) = Store::open(dir).unwrap();
    let staged = stage_restore(dir, &dir.join("sauvegarde.sqlite3")).unwrap();
    active
        .erase(&session("pendant"), Erasure::Session, 2)
        .unwrap();
    staged.commit(active, 3).unwrap();
    panic!("point de coupure non atteint");
}

fn interrupt(dir: &Path, step: &str) {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "storage::backup::tests::enfant_interrompu",
            "--nocapture",
        ])
        .env(CHILD, dir)
        .env("ZVENO_TEST_C03_ETAPE", step)
        .output()
        .unwrap();
    assert_eq!(
        output.status.code(),
        Some(CRASH),
        "{step} : {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn coupure_a_chaque_etape_puis_deux_reouvertures() {
    for step in [
        "copie",
        "rapport",
        "verrou",
        "suppressions",
        "copie-fermee",
        "base-fermee",
        "archive-copiee",
        "secours-durable",
        "remplacement",
        "dossiers-synchronises",
        "reprise",
        "verification",
        "fin",
    ] {
        let dir = scratch();
        prepare(&dir);
        interrupt(&dir, step);
        assert!(dir.join(DATABASE).is_file(), "{step}");
        let installed = matches!(
            step,
            "remplacement" | "dossiers-synchronises" | "reprise" | "verification" | "fin"
        );
        let expected = if installed { "restaurée" } else { "initiale" };
        for _ in 0..2 {
            let (store, book) = Store::open(&dir).unwrap();
            store.integrity_check().unwrap();
            assert_eq!(
                store.preference("version").unwrap().as_deref(),
                Some(expected),
                "{step}"
            );
            assert!(book.is_erased(&session("avant")), "{step}");
            assert_eq!(
                book.is_erased(&session("pendant")),
                !matches!(step, "copie" | "rapport"),
                "{step}"
            );
            assert!(
                store
                    .unfinished_sessions()
                    .unwrap()
                    .contains(&session("gardee"))
            );
            assert!(!dir.join(PENDING).exists());
            assert!(!dir.join(STAGING).exists());
        }
        let replaced = dir.join("remplacee-3.sqlite3");
        if installed || step == "secours-durable" {
            let old =
                Connection::open_with_flags(replaced, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
            let value: String = old
                .query_row(
                    "SELECT value FROM preferences WHERE key='version'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(value, "initiale");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn secours_recopie_sans_alias_meme_apres_une_seconde_coupure() {
    let dir = scratch();
    prepare(&dir);
    interrupt(&dir, "secours-durable");
    fs::remove_file(dir.join(DATABASE)).unwrap();
    interrupt(&dir, "secours-recopie");
    let (store, book) = Store::open(&dir).unwrap();
    assert!(book.is_erased(&session("pendant")));
    assert_eq!(
        store.preference("version").unwrap().as_deref(),
        Some("initiale")
    );
    assert_ne!(
        dir.join(DATABASE).metadata().unwrap().ino(),
        dir.join("remplacee-3.sqlite3").metadata().unwrap().ino()
    );
    assert!(!dir.join(PENDING).exists());
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reprise_ambigue_conserve_base_journal_et_secours() {
    let dir = scratch();
    prepare(&dir);
    interrupt(&dir, "remplacement");
    let active = dir.join(DATABASE);
    let previous = dir.join(PENDING);
    fs::write(&active, "endommagée").unwrap();
    assert!(Store::open(&dir).is_err());
    assert_eq!(fs::read_to_string(&active).unwrap(), "endommagée");
    assert!(previous.is_file());

    fs::remove_file(&active).unwrap();
    let wal = dir.join(format!("{DATABASE}-wal"));
    fs::write(&wal, "journal orphelin").unwrap();
    assert!(Store::open(&dir).is_err());
    assert!(!active.exists());
    assert_eq!(fs::read_to_string(wal).unwrap(), "journal orphelin");
    check_backup(&previous).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copie_videe_apres_le_rapport_et_dossier_etranger_preserve() {
    let dir = scratch();
    let backup = prepare(&dir);
    let staged = stage_restore(&dir, &backup).unwrap();
    fs::write(staged.workspace.path.join(DATABASE), []).unwrap();
    let other = dir.join(STAGING).join("edwin-1-2");
    private_dir(&other).unwrap();
    fs::write(other.join(DATABASE), "témoin").unwrap();
    let (store, _) = Store::open(&dir).unwrap();
    assert!(staged.commit(store, 3).is_err());
    assert_eq!(fs::read_to_string(other.join(DATABASE)).unwrap(), "témoin");
    let (store, _) = Store::open(&dir).unwrap();
    assert_eq!(
        store.preference("version").unwrap().as_deref(),
        Some("initiale")
    );
    drop(store);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn disque_plein_avant_et_apres_remplacement() {
    for (point, expected) in [
        ("plein-archive-copiee", "initiale"),
        ("plein-secours-durable", "initiale"),
        ("plein-remplacement", "restaurée"),
        ("plein-verification", "restaurée"),
    ] {
        let dir = scratch();
        let backup = prepare(&dir);
        let (active, _) = Store::open(&dir).unwrap();
        let staged = stage_restore(&dir, &backup).unwrap();
        FAULT.set(point.into());
        let result = staged.commit(active, 5);
        FAULT.set(String::new());
        let error = result.err().expect("le disque plein doit être signalé");
        let cause = match (expected, error) {
            ("restaurée", StoreError::RestorePending(cause)) => *cause,
            ("initiale", err) => err,
            (_, err) => panic!("remplacement non signalé à {point} : {err}"),
        };
        assert!(matches!(cause, StoreError::Io(e) if e.raw_os_error() == Some(libc::ENOSPC)));
        let (store, book) = Store::open(&dir).unwrap();
        store.integrity_check().unwrap();
        assert!(book.is_erased(&session("avant")));
        assert_eq!(
            store.preference("version").unwrap().as_deref(),
            Some(expected),
            "{point}"
        );
        assert!(!dir.join(PENDING).exists());
        drop(store);
        fs::remove_dir_all(dir).unwrap();
    }
}
