//! B01 · Instance unique par dossier, sur un bus D-Bus privé. Aucun bureau.
mod common;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use zveno::instance::{Start, Wake, start_on, start_with};

#[test]
fn relance_sur_le_meme_dossier_reaffiche_la_premiere_instance() {
    let private = common::bus::Bus::start();
    let bus = || Some(private.address.clone());

    let woken = Arc::new(AtomicUsize::new(0));
    let counter = woken.clone();
    let Start::First(first) = start_on(bus(), Path::new("/essai/carnet"), move || {
        counter.fetch_add(1, Ordering::SeqCst);
    }) else {
        panic!("la première instance doit réserver le dossier");
    };
    // Même dossier : la relance réaffiche la première et s'arrête.
    assert!(matches!(
        start_on(bus(), Path::new("/essai/carnet"), || {}),
        Start::Shown
    ));
    assert_eq!(
        first.shown.recv_timeout(Duration::from_secs(2)),
        Ok(Wake::Show),
        "demande d'affichage reçue"
    );
    assert_eq!(woken.load(Ordering::SeqCst), 1);
    // `--palette` : la relance demande aussi la barre centrale.
    assert!(matches!(
        start_with(bus(), Path::new("/essai/carnet"), Wake::Palette, || {}),
        Start::Shown
    ));
    assert_eq!(
        first.shown.recv_timeout(Duration::from_secs(2)),
        Ok(Wake::Palette)
    );
    // Autre dossier : instance indépendante.
    let Start::First(_other) = start_on(bus(), Path::new("/essai/jetable"), || {}) else {
        panic!("un autre dossier reste libre");
    };
    // Première instance fermée : le dossier redevient libre.
    drop(first);
    std::thread::sleep(Duration::from_millis(300));
    assert!(matches!(
        start_on(bus(), Path::new("/essai/carnet"), || {}),
        Start::First(_)
    ));
}
