//! C22 · Journal technique, dans son propre processus : il ne s'ouvre qu'une fois.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use eframe::egui;
use zveno::log::{self, Detail};
use zveno::speech::{Config, Decoder, Whisper};
use zveno::storage::Store;
use zveno::ui::{Carnet, SAVE_DELAY};

/// Mot fictif glissé partout où passe du texte. Il ne doit jamais atteindre le journal.
const SECRET: &str = "Zorglubine";

fn read(dir: &Path) -> String {
    log::flush();
    let mut names: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "log"))
        .collect();
    names.sort();
    names
        .iter()
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect()
}

fn frame(ctx: &egui::Context, carnet: &mut Carnet, events: Vec<egui::Event>) {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1100., 720.),
        )),
        events,
        ..Default::default()
    };
    ctx.run_ui(input, |ui| carnet.frame(ui))
        .drop_without_applying_deltas();
}

#[test]
fn journal_utile_sans_aucun_texte_de_la_personne() {
    let base = std::env::temp_dir().join(format!("zveno-c22-{SECRET}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let (data, logs) = (base.join("donnees"), base.join("journal"));
    log::start(&logs).unwrap();
    assert_eq!(log::detail(), Detail::Info);
    log::set_detail(Detail::Debug).unwrap();
    log::running();

    // Note, titre, export.
    let (store, book) = Store::open(&data).unwrap();
    let ctx = egui::Context::default();
    let mut carnet = Carnet::new(store, book, || {});
    carnet.new_note();
    frame(&ctx, &mut carnet, vec![]);
    frame(
        &ctx,
        &mut carnet,
        vec![egui::Event::Text(format!("{SECRET} a dit oui"))],
    );
    assert!(carnet.text().unwrap().contains(SECRET), "saisie reçue");
    let later = Instant::now() + SAVE_DELAY * 2;
    let end = Instant::now() + Duration::from_secs(5);
    while carnet.first_save.is_none() && Instant::now() < end {
        carnet.tick(later);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(carnet.first_save.is_some());
    carnet.start_export();
    frame(&ctx, &mut carnet, vec![]);
    carnet.shutdown();

    // Agenda fictif illisible, dans un dossier dont le nom contient aussi le mot.
    let ics = base.join("agenda.ics");
    std::fs::write(&ics, format!("SUMMARY:{SECRET}")).unwrap();
    let agenda = zveno::agenda::Watcher::start(
        move || vec![zveno::agenda::Source::File(ics.clone())],
        || {},
    );
    let end = Instant::now() + Duration::from_secs(5);
    while agenda.view().error.is_none() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }

    // Faux moteur : il transcrit le mot, le répète sur sa sortie d'erreur, puis s'arrête.
    let program = base.join("faux-moteur");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nprintf '1\\t1\\t1\\tready\\n'\nread h\nhead -c 6400 >/dev/null\n\
             echo 'error: {SECRET}' >&2\nprintf '1\\t1\\t1\\t{SECRET}\\n'\nread h\nexit 7\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut whisper = Whisper::new(Config {
        program,
        model: base.join("modele"),
        gpu: false,
        english: false,
    });
    assert_eq!(whisper.decode(&[1000; 3200]).unwrap(), SECRET);
    assert!(whisper.decode(&[1000; 3200]).is_err());

    // Plantage dont le message cite le texte.
    let crash = std::thread::spawn(|| panic!("découpe impossible dans {SECRET}")).join();
    assert!(crash.is_err());
    std::thread::sleep(Duration::from_millis(100));

    let text = read(&logs);
    for expected in [
        "journal.niveau choix=debug",
        "base.demande demande=brouillon",
        "interface.vue vue=note",
        "agenda.echec source=export",
        "moteur.demarrage moteur=whisper gpu=non pret=oui",
        "moteur.reponse moteur=whisper",
        "moteur.message moteur=whisper code=autre_erreur",
        "moteur.echec moteur=whisper",
        "sortie=7",
        "ERREUR application.plantage",
        "tests/journal.rs",
    ] {
        assert!(text.contains(expected), "{expected} absent :\n{text}");
    }
    assert!(!text.contains(SECRET), "texte retrouvé :\n{text}");

    log::set_detail(Detail::Errors).unwrap();
    log::info("ne.doit.pas.sortir", &[]);
    assert!(!read(&logs).contains("ne.doit.pas.sortir"));

    // Export privé et complet, puis effacement. Le niveau choisi reste.
    let out = log::export(&base, &[("notes", 1usize.into())]).unwrap();
    // Relu par un outil indépendant, qui vérifie aussi les sommes de contrôle.
    let script = "import sys,zipfile\nz=zipfile.ZipFile(sys.argv[1])\nassert z.testzip() is None\nfor n in z.namelist(): print('#',n); print(z.read(n).decode())";
    let copy = std::process::Command::new("python3")
        .args(["-I", "-c", script])
        .arg(&out)
        .output()
        .unwrap();
    assert!(
        copy.status.success(),
        "{}",
        String::from_utf8_lossy(&copy.stderr)
    );
    let copy = String::from_utf8(copy.stdout).unwrap();
    for expected in [
        "# systeme.txt",
        "processeur : ",
        "notes : 1",
        "-001.log",
        "moteur.echec",
    ] {
        assert!(copy.contains(expected), "{expected} absent :\n{copy}");
    }
    assert!(!copy.contains(SECRET));
    for name in ["USER", "HOSTNAME"] {
        if let Ok(v) = std::env::var(name).map(|v| v.split('@').next().unwrap().to_owned())
            && v.len() > 3
        {
            assert!(!copy.contains(&v), "{name} exporté");
        }
    }
    for file in [&out, &logs.join("niveau")] {
        let mode = std::fs::metadata(file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    log::erase().unwrap();
    assert_eq!(log::size(), 0);
    assert_eq!(
        std::fs::read_to_string(logs.join("niveau")).unwrap(),
        "erreurs"
    );

    // Témoin de fermeture : présent en marche, retiré à la fin.
    assert!(logs.join("en-cours").exists());
    log::stopped();
    assert!(!logs.join("en-cours").exists());
    std::fs::remove_dir_all(&base).unwrap();
}
