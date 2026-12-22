//! N03 · fenêtre du carnet sans écran : saisie, sauvegarde différée, sélection, aperçu.

mod common;

use std::time::{Duration, Instant};

use carnet_core::SaveStatus;
use eframe::egui;
use zveno::storage::Store;
use zveno::ui::{Carnet, SAVE_DELAY};

struct Harness {
    start: Instant,
    ctx: egui::Context,
    carnet: Carnet,
    width: f32,
}

impl Harness {
    fn open(dir: &std::path::Path) -> Self {
        let (store, book) = Store::open(dir).unwrap();
        Self::with(store, book)
    }

    fn with(store: Store, book: carnet_core::Notebook) -> Self {
        Self {
            start: Instant::now(),
            ctx: egui::Context::default(),
            carnet: Carnet::new(store, book, || {}),
            width: 1100.0,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width, 720.0),
            )),
            events,
            // Horloge réelle : egui groupe les annulations selon le temps écoulé.
            time: Some(self.start.elapsed().as_secs_f64()),
            ..Default::default()
        };
        let carnet = &mut self.carnet;
        self.ctx.run_ui(input, |ui| carnet.frame(ui))
    }

    fn render(&mut self, events: Vec<egui::Event>) {
        self.frame(events).drop_without_applying_deltas();
    }

    /// Demande de fermeture de la fenêtre, comme le bouton du gestionnaire de fenêtres.
    /// Renvoie les commandes émises : `CancelClose` tant que la sauvegarde n'est pas faite.
    fn request_close(&mut self) -> Vec<egui::ViewportCommand> {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width, 720.0),
            )),
            time: Some(self.start.elapsed().as_secs_f64()),
            ..Default::default()
        };
        input
            .viewports
            .entry(egui::ViewportId::ROOT)
            .or_default()
            .events
            .push(egui::ViewportEvent::Close);
        let carnet = &mut self.carnet;
        let output = self.ctx.run_ui(input, |ui| carnet.frame(ui));
        commands(output)
    }

    fn commands_of_next_frame(&mut self) -> Vec<egui::ViewportCommand> {
        let output = self.frame(vec![]);
        commands(output)
    }

    fn key(&mut self, key: egui::Key) {
        self.render(vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }]);
    }

    fn type_text(&mut self, text: &str) {
        for c in text.chars() {
            // Comme un clavier : Entrée est une touche, pas un évènement texte.
            let event = if c == '\n' {
                egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }
            } else {
                egui::Event::Text(c.to_string())
            };
            self.render(vec![event]);
        }
    }

    /// Images successives jusqu'à la condition, sans dépasser 5 s.
    fn until(&mut self, mut done: impl FnMut(&Carnet) -> bool) {
        let start = Instant::now();
        while !done(&self.carnet) {
            assert!(start.elapsed() < Duration::from_secs(5), "délai dépassé");
            std::thread::sleep(Duration::from_millis(20));
            self.render(vec![]);
        }
    }

    fn selection(&self) -> Option<(usize, usize)> {
        let state = egui::TextEdit::load_state(&self.ctx, egui::Id::unique("carnet-editeur"))?;
        let range = state.cursor.char_range()?;
        let (a, b) = (range.primary.index.0, range.secondary.index.0);
        Some((a.min(b), a.max(b)))
    }

    fn select(&self, start: usize, end: usize) {
        let id = egui::Id::unique("carnet-editeur");
        let mut state = egui::TextEdit::load_state(&self.ctx, id).unwrap();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::two(
                egui::text::CCursor::new(start),
                egui::text::CCursor::new(end),
            )));
        state.store(&self.ctx, id);
    }

    fn focused(&self) -> bool {
        self.ctx
            .memory(|m| m.has_focus(egui::Id::unique("carnet-editeur")))
    }
}

fn commands(output: egui::FullOutput) -> Vec<egui::ViewportCommand> {
    let commands = output
        .viewport_output
        .get(&egui::ViewportId::ROOT)
        .map(|v| v.commands.clone())
        .unwrap_or_default();
    output.drop_without_applying_deltas();
    commands
}

fn saved(c: &Carnet) -> bool {
    matches!(c.status(), Some(SaveStatus::Saved(_)))
}

#[test]
fn ctrl_n_ouvre_une_note_saisie_regroupee_puis_relue() {
    let dir = common::scratch("n03", "saisie");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    assert!(h.focused(), "le curseur est dans la nouvelle note");
    h.type_text("# Réunion PDF\nGarder le plan, été");
    assert_eq!(h.carnet.text(), Some("# Réunion PDF\nGarder le plan, été"));
    assert_eq!(h.carnet.status(), Some(SaveStatus::Modified));
    std::thread::sleep(SAVE_DELAY);
    h.until(saved);
    assert_eq!(h.carnet.entries()[0].title, "Réunion PDF");
    let (_, book) = h.carnet.shutdown().unwrap();

    // 34 frappes, une seule révision écrite après la création.
    let (id, rev) = book.notes().next().unwrap();
    assert_eq!(rev.number().get(), 2, "{id:?}");
    let (_, reopened) = Store::open(&dir).unwrap();
    let mut h = Harness {
        start: Instant::now(),
        ctx: egui::Context::default(),
        carnet: Carnet::new(Store::open(&dir).unwrap().0, reopened, || {}),
        width: 1100.0,
    };
    h.render(vec![]);
    assert_eq!(h.carnet.entries().len(), 1);
    let id = h.carnet.entries()[0].id.clone();
    h.carnet.open(&id);
    assert_eq!(h.carnet.text(), Some("# Réunion PDF\nGarder le plan, été"));
    h.carnet.shutdown();
}

#[test]
fn selection_et_focus_survivent_aux_accuses_et_au_redimensionnement() {
    let dir = common::scratch("n03", "selection");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("garder mémoire");
    h.select(7, 14);
    h.render(vec![]);
    // Accusé de sauvegarde reçu pendant que la sélection est active.
    std::thread::sleep(SAVE_DELAY);
    h.until(saved);
    assert_eq!(h.selection(), Some((7, 14)));
    assert!(h.focused());
    // L'aperçu remplace l'éditeur, fenêtre étroite puis large ; au retour, sélection et
    // focus intacts.
    h.width = 480.0;
    h.carnet.show_preview = true;
    h.render(vec![]);
    h.render(vec![]);
    h.width = 1300.0;
    h.render(vec![]);
    h.carnet.show_preview = false;
    h.render(vec![]);
    h.render(vec![]);
    assert_eq!(h.selection(), Some((7, 14)));
    assert!(h.focused());
    // La correction s'applique à la sélection conservée.
    h.key(egui::Key::B);
    assert_eq!(h.carnet.text(), Some("garder **mémoire**"));
    assert_eq!(h.selection(), Some((9, 16)));
    h.type_text("!");
    assert_eq!(h.carnet.text(), Some("garder **!**"));
    h.carnet.shutdown();
}

/// Les puces longues de l'aperçu (compte rendu) passent à la ligne dans la colonne,
/// au lieu de déborder à droite et d'élargir la page au défilement.
#[test]
fn apercu_borne_les_lignes_longues_a_la_colonne() {
    let dir = common::scratch("n03", "apercu-largeur");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    let long = "Il faut vérifier que le rapport global et le détail restent cohérents ".repeat(4);
    h.type_text(&format!(
        "## Actions\n- {long}\n- **Kevin** {long}\n\n{long}\n\n## Questions ouvertes\n- {long}"
    ));
    h.carnet.show_preview = true;
    let widest = |h: &mut Harness, width: f32| {
        h.width = width;
        let mut widest = 0.0_f32;
        for _ in 0..3 {
            let output = h.frame(vec![]);
            for shape in &output.shapes {
                if let egui::Shape::Text(text) = &shape.shape
                    && text.galley.text().contains("rapport global")
                {
                    widest = widest.max(text.galley.size().x);
                }
            }
            output.drop_without_applying_deltas();
        }
        widest
    };
    use zveno::ui::theme::{MEASURE, MEASURE_WIDE};
    // Fenêtre moyenne : colonne de lecture confortable, lignes passées à la ligne.
    let medium = widest(&mut h, 1100.0);
    assert!(medium > 400.0 && medium <= MEASURE, "{medium} pt à 1100");
    // Plein écran : la colonne s'élargit sans dépasser la largeur maximale.
    let wide = widest(&mut h, 1900.0);
    assert!(wide > 900.0 && wide <= MEASURE_WIDE, "{wide} pt à 1900");
    h.carnet.shutdown();
}

#[test]
fn apercu_avec_ressources_distantes_ne_charge_rien() {
    let dir = common::scratch("n03", "apercu");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("![plan](https://exemple.invalid/p.png) [lien](http://exemple.invalid)");
    h.carnet.show_preview = true;
    let output = h.frame(vec![]);
    // Aucune requête : pas de chargeur d'octets ni d'image, et aucune ouverture d'URL demandée.
    h.ctx
        .loaders()
        .bytes
        .lock()
        .iter()
        .for_each(|l| assert!(!l.id().contains("http"), "chargeur réseau {}", l.id()));
    assert!(h.ctx.loaders().image.lock().is_empty());
    assert!(
        output
            .platform_output
            .commands
            .iter()
            .all(|c| !matches!(c, egui::OutputCommand::OpenUrl(_)))
    );
    output.drop_without_applying_deltas();
    h.carnet.shutdown();
}

#[test]
fn changer_de_note_sauvegarde_sans_attendre_la_pause() {
    let dir = common::scratch("n03", "changement");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("Première");
    // Nouvelle note immédiatement : la première est envoyée sans attendre SAVE_DELAY.
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("Seconde");
    let (_, book) = h.carnet.shutdown().unwrap();
    let mut texts: Vec<String> = book
        .notes()
        .map(|(_, r)| r.content().blocks[0].text.clone())
        .collect();
    texts.sort();
    assert_eq!(texts, ["Première", "Seconde"]);
}

#[test]
fn collage_multiligne_et_annulation_passent_par_la_sauvegarde() {
    let dir = common::scratch("n03", "collage");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("Début");
    // Au-delà de `stable_time` (1 s) : le collage forme un nouveau groupe d'annulation.
    std::thread::sleep(Duration::from_millis(1100));
    h.render(vec![]);
    h.render(vec![egui::Event::Paste("\n- ligne collée\n- é à ç".into())]);
    assert_eq!(h.carnet.text(), Some("Début\n- ligne collée\n- é à ç"));
    h.key(egui::Key::Z);
    assert_eq!(h.carnet.text(), Some("Début"), "Ctrl+Z annule le collage");
    std::thread::sleep(SAVE_DELAY);
    h.until(saved);
    let (_, book) = h.carnet.shutdown().unwrap();
    let (_, rev) = book.notes().next().unwrap();
    assert_eq!(rev.content().blocks[0].text, "Début");
}

#[test]
fn exporter_depuis_la_fenetre_previsualise_puis_ecrit_sans_ecraser() {
    let dir = common::scratch("n03", "export-fenetre");
    let dest = common::scratch("n03", "export-destination");
    std::fs::create_dir_all(&dest).unwrap();
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("# Bilan/PDF\nTexte privé");
    // Export immédiat : le brouillon non encore sauvegardé part avant l'aperçu.
    h.carnet.start_export();
    h.until(|c| {
        matches!(
            c.export.as_ref().and_then(|p| p.preview.as_ref()),
            Some(Ok(_))
        )
    });
    let panel = h.carnet.export.as_ref().unwrap();
    let preview = panel.preview.clone().unwrap().unwrap();
    assert_eq!(panel.revision.map(|r| r.get()), Some(2));
    assert!(preview.starts_with("# Bilan/PDF\n\n*"), "{preview}");
    assert!(!preview.contains("Texte privé"), "privé exclu par défaut");

    let panel = h.carnet.export.as_mut().unwrap();
    panel.include_private = true;
    panel.dir = dest.display().to_string();
    h.carnet.request_export(false);
    h.until(|c| {
        matches!(c.export.as_ref().and_then(|p| p.preview.as_ref()), Some(Ok(t)) if t.contains("Texte privé"))
    });
    for expected in ["Créé : ", "Créé sous un autre nom"] {
        h.carnet.request_export(true);
        h.until(|c| {
            c.export
                .as_ref()
                .and_then(|p| p.message.as_deref())
                .is_some_and(|m| m.starts_with(expected))
        });
    }
    let mut names: Vec<_> = std::fs::read_dir(&dest)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["Bilan-PDF (2).md", "Bilan-PDF.md"]);
    h.carnet.shutdown();
}

#[test]
fn deux_notes_capture_refusee_projet_puis_reprise_apres_redemarrage() {
    let dir = common::scratch("n04", "reprise");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("Première note");
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("# Point PDF\nGarder le plan");
    // Capture refusée : aucun périphérique, la note reste ouverte et modifiable.
    h.carnet.capture_prompt = true;
    h.render(vec![]);
    assert!(h.carnet.capture_prompt);
    h.carnet.refuse_capture();
    h.render(vec![]);
    assert_eq!(h.carnet.captures_refused, 1);
    assert!(h.focused(), "la saisie reprend dans la note");
    h.type_text(" sans capture");
    let now = Instant::now();
    h.carnet.set_project("pdf".into(), now);
    h.carnet.set_title("Point PDF · décembre".into(), now);
    h.type_text(".");
    std::thread::sleep(SAVE_DELAY);
    h.until(saved);
    assert!(
        h.request_close().is_empty(),
        "tout est sauvegardé : fermeture libre"
    );
    let (_, book) = h.carnet.shutdown().unwrap();
    assert_eq!(book.notes().count(), 2);

    // Redémarrage : la dernière note modifiée est rouverte, avec titre, projet et texte.
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    assert_eq!(h.carnet.title(), Some("Point PDF · décembre"));
    assert_eq!(h.carnet.project(), Some("pdf"));
    assert_eq!(
        h.carnet.text(),
        Some("# Point PDF\nGarder le plan sans capture.")
    );
    assert!(h.carnet.entries().iter().any(|e| e.project == "pdf"));
    // Le titre manuel ne suit plus la première ligne.
    h.type_text("!");
    assert_eq!(h.carnet.title(), Some("Point PDF · décembre"));
    h.carnet.shutdown();
}

#[test]
fn la_confirmation_audio_ne_suit_pas_un_changement_de_note() {
    let dir = common::scratch("a02", "confirmation");
    let mut h = Harness::open(&dir);
    h.key(egui::Key::N);
    let first = h.carnet.open_note().unwrap().clone();
    h.carnet.capture_prompt = true;
    h.key(egui::Key::N);
    assert_ne!(h.carnet.open_note(), Some(&first));
    assert!(!h.carnet.capture_prompt);
    h.carnet.capture_prompt = true;
    h.carnet.open(&first);
    assert!(!h.carnet.capture_prompt);
    h.carnet.capture_prompt = true;
    h.request_close();
    assert!(!h.carnet.capture_prompt);
    h.carnet.shutdown();
}

#[test]
fn fermeture_attend_la_sauvegarde_en_cours() {
    let dir = common::scratch("n04", "fermeture");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("Dernier mot");
    // Fermeture avant la pause de frappe : refusée tant que l'accusé n'est pas arrivé.
    let first = h.request_close();
    assert!(
        first.contains(&egui::ViewportCommand::CancelClose),
        "{first:?}"
    );
    assert_eq!(h.carnet.closing, Some(zveno::ui::Closing::Waiting));
    let start = Instant::now();
    let mut closed = false;
    while start.elapsed() < Duration::from_secs(5) && !closed {
        std::thread::sleep(Duration::from_millis(10));
        closed = h
            .commands_of_next_frame()
            .contains(&egui::ViewportCommand::Close);
    }
    assert!(closed, "fermeture envoyée après l'accusé");
    assert!(saved(&h.carnet));
    let (_, book) = h.carnet.shutdown().unwrap();
    assert_eq!(
        book.notes().next().unwrap().1.content().blocks[0].text,
        "Dernier mot"
    );
}

#[test]
fn sauvegarde_en_echec_a_la_fermeture_est_explicite() {
    let dir = common::scratch("n04", "echec");
    let (store, book) = Store::open(&dir).unwrap();
    store.limit_size_to_current(0).unwrap();
    let mut h = Harness::with(store, book);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.until(|c| !c.errors().is_empty() || c.status().is_some());
    h.render(vec![egui::Event::Paste(
        "texte qui ne tient pas ".repeat(4000),
    )]);
    std::thread::sleep(SAVE_DELAY);
    h.until(|c| matches!(c.status(), Some(SaveStatus::Failed(_))) || !c.errors().is_empty());
    let commands = h.request_close();
    assert!(commands.contains(&egui::ViewportCommand::CancelClose));
    assert!(
        matches!(h.carnet.closing, Some(zveno::ui::Closing::Failed(_))),
        "{:?}",
        h.carnet.closing
    );
    // Toujours refusée tant que l'utilisateur n'a pas choisi.
    assert!(
        h.request_close()
            .contains(&egui::ViewportCommand::CancelClose)
    );
    h.carnet.shutdown();
}

#[test]
fn historique_classe_par_jour_local_autour_de_minuit() {
    use carnet_core::{AuthorId, Command, CommandId, Content, NoteDate, NoteId, SessionId};
    let dir = common::scratch("n04", "jours");
    let (mut store, mut book) = Store::open(&dir).unwrap();
    // 23:30 et 00:30 à Paris (UTC+1) : deux jours différents, même jour en UTC.
    for (id, utc) in [
        ("avant", 1_797_546_600_000_i64),
        ("apres", 1_797_550_200_000),
    ] {
        let command = Command::Create {
            id: CommandId::new(format!("c-{id}")).unwrap(),
            session: SessionId::new(format!("s-{id}")).unwrap(),
            note: NoteId::new(id).unwrap(),
            date: NoteDate::new(utc, 60, "Europe/Paris").unwrap(),
            author: AuthorId::new("moi").unwrap(),
            content: Content {
                title: id.into(),
                project: None,
                blocks: vec![],
            },
        };
        let carnet_core::Change::New(pending) = book.prepare(command).unwrap() else {
            panic!()
        };
        store.write(&pending).unwrap();
        book.confirm(pending).unwrap();
    }
    let mut h = Harness::with(store, book);
    h.render(vec![]);
    let days: Vec<(String, String)> = h
        .carnet
        .entries()
        .iter()
        .map(|e| (e.title.clone(), e.day()))
        .collect();
    assert_eq!(
        days,
        [
            ("apres".to_owned(), "2026-12-18".to_owned()),
            ("avant".to_owned(), "2026-12-17".to_owned())
        ]
    );
    h.carnet.shutdown();
}

#[test]
fn resultat_de_relecture_sans_deplacement_du_curseur() {
    let dir = common::scratch("r03", "curseur");
    common::populate(&dir, &["A"]);
    let mut h = Harness::open(&dir);
    h.carnet.open(&carnet_core::NoteId::new("note-A").unwrap());
    h.render(vec![]);
    h.select(2, 6);
    h.carnet.show_review();
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(5));
        h.render(vec![]);
    }
    assert_eq!(h.selection(), Some((2, 6)));
    assert!(h.focused());
    h.type_text("ici");
    assert_eq!(h.carnet.text(), Some("MAiciEV-A"));
    h.carnet.shutdown();
}

#[test]
fn fermeture_avec_retours_en_attente_et_derniere_frappe() {
    let dir = common::scratch("s04", "fermeture-charge");
    let mut h = Harness::open(&dir);
    for _ in 0..(zveno::storage::QUEUE_CAPACITY * 3) {
        h.carnet.new_note();
        if !h.carnet.errors().is_empty() {
            break;
        }
    }
    let count = h.carnet.entries().len();
    let note = h.carnet.open_note().unwrap().clone();
    h.carnet.edit("Dernière frappe".into(), Instant::now());
    let (_, book) = h.carnet.shutdown().unwrap();
    assert_eq!(book.notes().count(), count);
    assert_eq!(
        book.current(&note).unwrap().content().blocks[0].text,
        "Dernière frappe"
    );
}

#[test]
fn reunion_de_l_agenda_prepare_une_note_et_icone_sans_demarrage() {
    use zveno::agenda::Meeting;
    use zveno::tray::{TrayCommand, TrayPhase};
    let dir = common::scratch("b02", "preparer");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    // Aucune note ouverte : l'icône ne propose pas d'enregistrer et le clic ne fait rien.
    let state = h.carnet.tray_state();
    assert_eq!(state.phase, TrayPhase::Idle);
    if !state.note {
        h.carnet.tray_command(TrayCommand::Record, &h.ctx.clone());
        assert!(!h.carnet.capture_prompt);
    }
    let meeting = Meeting {
        uid: "hebdo@fictif".into(),
        title: "Hebdo programme".into(),
        start_utc_ms: 0,
        end_utc_ms: 0,
        location: None,
        attendees: vec!["Alice Fictive".into()],
        ..Default::default()
    };
    h.carnet.prepare_meeting(&meeting);
    h.render(vec![]);
    assert_eq!(h.carnet.title(), Some("Hebdo programme"));
    // La fenêtre de choix des sources est ouverte, rien n'est démarré.
    assert!(h.carnet.capture_prompt);
    assert_eq!(h.carnet.tray_state().phase, TrayPhase::Idle);
    assert!(h.carnet.tray_state().note);
    // Pause et arrêt sans capture en cours sont sans effet.
    h.carnet.tray_command(TrayCommand::Pause, &h.ctx.clone());
    h.carnet.tray_command(TrayCommand::Stop, &h.ctx.clone());
    assert_eq!(h.carnet.tray_state().phase, TrayPhase::Idle);
}

#[test]
fn participants_copies_dans_la_note_seulement_si_choisi() {
    use zveno::agenda::Meeting;
    let start = 1_798_621_200_000;
    let mut attendees = vec!["Alice\nFictive".to_owned(), "bob@exemple.invalid".into()];
    attendees.extend((0..40).map(|i| format!("Invité {i}")));
    let meeting = Meeting {
        uid: "point@fictif".into(),
        title: "Point fictif".into(),
        start_utc_ms: start,
        end_utc_ms: start + 30 * 60_000,
        attendees,
        ..Default::default()
    };
    for on in [false, true] {
        let dir = common::scratch("l08", if on { "oui" } else { "non" });
        let session = {
            let (mut store, _) = Store::open(&dir).unwrap();
            if on {
                store.set_preference("participants_note", "oui").unwrap();
            }
            drop(store);
            let mut h = Harness::open(&dir);
            h.render(vec![]);
            h.carnet.prepare_meeting(&meeting);
            h.render(vec![]);
            assert_eq!(h.carnet.title(), Some("Point fictif"));
            for _ in 0..200 {
                h.render(vec![]);
                if saved(&h.carnet) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(saved(&h.carnet));
            h.carnet.entries()[0].clone()
        };
        let (store, book) = Store::open(&dir).unwrap();
        let blocks = &book.current(&session.id).unwrap().content().blocks;
        let text = &blocks[0].text;
        if on {
            assert!(text.contains("Participants · Alice Fictive, bob@exemple.invalid, Invité 0"));
            assert!(text.contains("Invité 27 et 12 autres\n") && !text.contains("Invité 28"));
        } else {
            assert!(!text.contains("Alice"), "rien sans accord : {text}");
        }
        // Jamais dans les sources d'une synthèse, locale ou distante.
        let sources = store
            .session_selection(&book, &session.session, &session.id)
            .unwrap();
        assert_eq!(sources.entries().count(), 0);
    }
}

#[test]
fn avec_l_icone_fermer_masque_et_quitter_ferme() {
    let dir = common::scratch("b01", "arriere-plan");
    let mut h = Harness::open(&dir);
    h.carnet.keep_in_background = true;
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("Brouillon");
    assert_eq!(h.carnet.status(), Some(SaveStatus::Modified));
    let hidden = h.request_close();
    assert!(hidden.contains(&egui::ViewportCommand::CancelClose));
    assert!(hidden.contains(&egui::ViewportCommand::Visible(false)));
    // Fenêtre masquée : la logique d'arrière-plan sauvegarde sans dessiner.
    let ctx = h.ctx.clone();
    for _ in 0..100 {
        h.carnet.background(&ctx);
        if saved(&h.carnet) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(saved(&h.carnet), "brouillon sauvegardé en arrière-plan");
    // « Quitter » dans l'icône : la fermeture suit son cours normal.
    h.carnet.quit();
    let closing = h.request_close();
    assert!(!closing.contains(&egui::ViewportCommand::Visible(false)));
}

#[test]
fn visio_detectee_propose_une_note_sans_demarrer() {
    use std::sync::{Arc, atomic::AtomicBool};
    use zveno::capture::meeting_apps::Watcher;
    let dir = common::scratch("b05", "visio");
    let mut h = Harness::open(&dir);
    let (tx, found) = std::sync::mpsc::channel();
    let capturing = Arc::new(AtomicBool::new(true));
    h.carnet.attach_visio(Watcher {
        capturing: capturing.clone(),
        found,
    });
    h.render(vec![]);
    // L'interface publie l'état de la capture : aucune en cours.
    assert!(!capturing.load(std::sync::atomic::Ordering::Relaxed));
    assert_eq!(h.carnet.visio_prompt(), None);
    tx.send("Zoom".into()).unwrap();
    h.render(vec![]);
    assert_eq!(h.carnet.visio_prompt(), Some("Zoom"));
    assert!(!h.carnet.capture_prompt);
    h.carnet.prepare_visio();
    h.render(vec![]);
    assert_eq!(h.carnet.visio_prompt(), None);
    assert!(h.carnet.capture_prompt, "choix des sources ouvert");
    assert_eq!(
        h.carnet.tray_state().phase,
        zveno::tray::TrayPhase::Idle,
        "rien ne démarre"
    );
}

#[test]
fn gabarits_du_poste_gardes_d_une_note_a_l_autre() {
    use carnet_core::templates::Template;
    use zveno::agenda::Meeting;
    let dir = common::scratch("l04", "gabarits");
    {
        let (mut store, _) = Store::open(&dir).unwrap();
        store.set_preference("gabarit_defaut", "libre").unwrap();
        store
            .set_preference("gabarit_reunion:hebdo@fictif", "individuel")
            .unwrap();
    }
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    for _ in 0..2 {
        h.key(egui::Key::N);
        h.render(vec![]);
        assert_eq!(h.carnet.review_template(), Template::Free);
    }
    let meeting = |uid: &str| Meeting {
        uid: uid.into(),
        title: "Hebdo".into(),
        start_utc_ms: 0,
        end_utc_ms: 0,
        location: None,
        attendees: vec![],
        ..Default::default()
    };
    h.carnet.prepare_meeting(&meeting("hebdo@fictif"));
    assert_eq!(h.carnet.review_template(), Template::Individual);
    h.carnet.capture_prompt = false;
    h.carnet.prepare_meeting(&meeting("autre@fictif"));
    assert_eq!(h.carnet.review_template(), Template::Free);
}

#[test]
fn panneau_du_verbatim_garde_sa_largeur() {
    let dir = common::scratch("e01", "verbatim-largeur");
    let mut h = Harness::open(&dir);
    // Avec un moteur réglé, le champ « Poser une question » s'affiche : c'est lui qui
    // faisait grandir le panneau. Le moteur fictif n'est jamais lancé.
    h.carnet.probe_local_engine(zveno::inference::LocalConfig {
        program: dir.join("moteur-fictif"),
        model: dir.join("modele-fictif"),
        gpu: false,
        gpu_program: None,
    });
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.carnet.show_transcript(None);
    let width = |h: &Harness| h.carnet.probe_transcript_width();
    for _ in 0..10 {
        h.render(vec![]);
    }
    let settled = width(&h);
    assert!(settled > 0.0, "panneau du verbatim affiché");
    for _ in 0..60 {
        h.render(vec![]);
    }
    assert_eq!(width(&h), settled, "le panneau grandit tout seul");
    assert!(settled < h.width * 0.6 + 1.0, "{settled}");
}

#[test]
fn barre_centrale_trouve_une_note_et_l_ouvre_au_clavier() {
    let dir = common::scratch("e01", "barre-centrale");
    let mut h = Harness::open(&dir);
    h.render(vec![]);
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("# Salon\nMARQBARRE budget validé");
    std::thread::sleep(SAVE_DELAY);
    h.until(saved);
    let wanted = h.carnet.open_note().unwrap().clone();
    h.key(egui::Key::N);
    h.render(vec![]);
    h.type_text("# Autre note");
    std::thread::sleep(SAVE_DELAY);
    h.until(saved);
    assert_ne!(h.carnet.open_note(), Some(&wanted));

    // Ctrl+Espace ouvre la barre, le curseur y est déjà.
    h.key(egui::Key::Space);
    assert!(h.carnet.probe_command_bar_open());
    h.render(vec![]);
    h.type_text("MARQBARRE");
    // Laisser revenir la recherche, puis Entrée ouvre le premier résultat.
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(400) {
        std::thread::sleep(Duration::from_millis(20));
        h.render(vec![]);
    }
    h.type_text("\n");
    h.until(|c| c.open_note() == Some(&wanted));
    assert!(!h.carnet.probe_command_bar_open());

    // Ctrl+K rouvre, Échap ferme sans rien changer.
    h.key(egui::Key::K);
    assert!(h.carnet.probe_command_bar_open());
    h.render(vec![egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    h.render(vec![]);
    assert!(!h.carnet.probe_command_bar_open());
    assert_eq!(h.carnet.open_note(), Some(&wanted));
}

/// Textes dessinés dans une image, avec leur position.
fn texts(output: egui::FullOutput) -> Vec<(String, egui::Pos2)> {
    let found = output
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos)),
            _ => None,
        })
        .collect();
    output.drop_without_applying_deltas();
    found
}

#[test]
fn calendrier_montre_la_semaine_et_la_fiche_de_reunion() {
    use zveno::agenda::{Source, Watcher};
    let dir = common::scratch("b06", "calendrier");
    // Réunion fictive qui commence maintenant : toujours dans la semaine affichée.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let stamp = |s: i64| {
        jiff::Timestamp::from_second(s - s % 60)
            .unwrap()
            .strftime("%Y%m%dT%H%M%SZ")
            .to_string()
    };
    let ics = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:cal@fictif\r\nSUMMARY:Point fictif\r\n\
DTSTART:{}\r\nDTEND:{}\r\nX-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r\n\
ATTACH;FILENAME=Notes de Gemini:https://docs.google.com/document/d/fictif\r\n\
ATTENDEE;CN=Alice Fictive:mailto:alice@exemple.test\r\n\
DESCRIPTION:Ordre du jour fictif\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        stamp(now),
        stamp(now + 1800)
    );
    let mut h = Harness::open(&dir);
    let file = zveno::agenda_file::path(&dir);
    std::fs::write(&file, ics).unwrap();
    h.carnet.data_dir = Some(dir.clone());
    h.carnet.attach_agenda(Watcher::start(
        // Lien refusé d'abord (non HTTPS, sans réseau) : l'export importé prend le relais.
        move || {
            vec![
                Source::Link("http://exemple.invalid/agenda.ics".into()),
                Source::File(file.clone()),
            ]
        },
        || {},
    ));
    h.carnet.show_calendar();
    let mut block = None;
    for _ in 0..100 {
        let out = h.frame(vec![]);
        block = texts(out)
            .into_iter()
            .find(|(t, _)| t == "Point fictif")
            .map(|(_, p)| p);
        if block.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    block.expect("réunion dessinée dans la semaine");
    let view = h.carnet.agenda_view().expect("agenda branché");
    assert!(view.link && view.error.is_none());
    assert_eq!(view.link_error, Some(zveno::agenda::AgendaError::Link));
    // Position relue sur une image stable.
    let block = texts(h.frame(vec![]))
        .into_iter()
        .find(|(t, _)| t == "Point fictif")
        .map(|(_, p)| p);
    let at = block.expect("réunion toujours dessinée") + egui::vec2(4., 4.);
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Default::default(),
    };
    h.render(vec![egui::Event::PointerMoved(at)]);
    h.render(vec![button(true)]);
    h.render(vec![button(false)]);
    let shown: Vec<String> = texts(h.frame(vec![])).into_iter().map(|(t, _)| t).collect();
    for expected in [
        "Rejoindre Google Meet",
        "      Notes de Gemini",
        "Participants · 1",
        "Ordre du jour fictif",
    ] {
        assert!(
            shown.iter().any(|t| t == expected),
            "{expected} absent de la fiche : {shown:?}"
        );
    }
}
