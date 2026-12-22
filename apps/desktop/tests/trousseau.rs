//! S02 · trousseau Secret Service réel, mais isolé : bus D-Bus privé et gnome-keyring jetable.
//!
//! Ignoré par défaut. Lancer `tools/trousseau_isole.sh`, qui prépare l'environnement et pose
//! `ZVENO_TROUSSEAU_ISOLE`. Sans cette variable, le test refuse de toucher au trousseau.

use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use zveno::inference::{
    Budget, Client, KeyringSecrets, RecordingExchange, Secret, SecretError, SecretStore,
    SynthesisRequest, Transport, TransportError,
};

const SECRET: &str = "CLE-FICTIVE-TROUSSEAU-5d0e";
const SERVICE: &str = "zveno-test";
const ACCOUNT: &str = "fournisseur-fictif";

fn isolated_data_dir() -> std::path::PathBuf {
    let data = std::env::var_os("ZVENO_TROUSSEAU_ISOLE")
        .expect("lancer tools/trousseau_isole.sh : refus de toucher au trousseau de la session");
    let data = std::path::PathBuf::from(data);
    assert_eq!(
        std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from),
        Some(data.clone()),
        "XDG_DATA_HOME doit pointer vers le trousseau jetable"
    );
    data
}

/// Lecture bornée dans le temps : une invite de déverrouillage sans écran ne doit pas bloquer.
fn read_within(limit: Duration) -> Result<Secret, SecretError> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(KeyringSecrets::open(SERVICE, ACCOUNT).and_then(|s| s.read()));
    });
    rx.recv_timeout(limit)
        .expect("lecture du trousseau bloquée au-delà du délai")
}

fn request() -> SynthesisRequest {
    SynthesisRequest {
        sources: Vec::new(),
        progress: Default::default(),
        body: "[S1 v1] texte fictif\n".into(),
        destination: "https://api.permis.invalid/v1".into(),
        model: "modele-fictif".into(),
        reserve_micro_euros: 10,
    }
}

#[test]
#[ignore = "trousseau isolé : tools/trousseau_isole.sh"]
fn cle_lue_dans_le_trousseau_puis_refus_une_fois_verrouille() {
    let data = isolated_data_dir();
    let keyring = KeyringSecrets::open(SERVICE, ACCOUNT).unwrap();
    keyring.delete().unwrap();
    assert_eq!(keyring.read().err(), Some(SecretError::Missing));

    keyring.save(&Secret::new(SECRET)).unwrap();
    assert_eq!(keyring.read().unwrap().expose(), SECRET.as_bytes());
    let guarded = Client::new(
        vec!["api.permis.invalid".into()],
        keyring,
        Budget::new(100),
        RecordingExchange::new(200, r#"{"propositions":[]}"#, None),
    );
    assert!(guarded.send(&request()).is_ok());
    assert_eq!(
        guarded.exchange().received()[0].authorization,
        SECRET.as_bytes()
    );

    // Le fichier du trousseau sur disque ne contient pas la clé en clair.
    let file = std::fs::read(data.join("keyrings/login.keyring")).unwrap();
    assert!(!file.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));

    // Changement de nom : le secret rangé sous l'ancien service est lu puis déplacé.
    let former = KeyringSecrets::open("ancien-nom-test", ACCOUNT).unwrap();
    former.save(&Secret::new("CLE-FICTIVE-ANCIENNE")).unwrap();
    let renamed =
        KeyringSecrets::open_renamed("nouveau-nom-test", "ancien-nom-test", ACCOUNT).unwrap();
    assert_eq!(renamed.read().unwrap().expose(), b"CLE-FICTIVE-ANCIENNE");
    assert_eq!(former.read().err(), Some(SecretError::Missing));
    assert_eq!(renamed.read().unwrap().expose(), b"CLE-FICTIVE-ANCIENNE");
    former.save(&Secret::new("CLE-FICTIVE-ANCIENNE")).unwrap();
    renamed.delete().unwrap();
    assert_eq!(renamed.read().err(), Some(SecretError::Missing));

    // Verrouillage par l'API Secret Service, comme à la mise en veille de la session.
    let status = Command::new("gdbus")
        .args([
            "call",
            "--session",
            "--dest",
            "org.freedesktop.secrets",
            "--object-path",
            "/org/freedesktop/secrets",
            "--method",
            "org.freedesktop.Secret.Service.Lock",
            "['/org/freedesktop/secrets/collection/login']",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(
        read_within(Duration::from_secs(30)).err(),
        Some(SecretError::Locked)
    );
    let locked = Client::new(
        vec!["api.permis.invalid".into()],
        KeyringSecrets::open(SERVICE, ACCOUNT).unwrap(),
        Budget::new(100),
        RecordingExchange::new(200, r#"{"propositions":[]}"#, None),
    );
    assert_eq!(
        locked.send(&request()),
        Err(TransportError::SecretUnavailable(SecretError::Locked))
    );
    assert_eq!(locked.exchange().calls(), 0);
    assert_eq!(locked.budget().ledger().reserved, 0);
}
