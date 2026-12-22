//! D02 · recherche dans les versions courantes, après correction et après oubli.

mod common;
mod corpus;

use std::time::{Duration, Instant};

use carnet_core::{Command, Notebook, ProjectId, RevisionNumber, SaveStatus};
use eframe::egui;
use zveno::storage::{Erasure, Filter, Hit, HitKind, Store};
use zveno::ui::Carnet;

use common::{DAY, T0, edit, scratch, segment, sid};

fn hits(store: &Store, query: &str) -> Vec<Hit> {
    store.search(query, &Filter::default(), 50).unwrap()
}

#[test]
fn mille_notes_accents_prefixes_references_et_filtres_inclusifs() {
    let (store, _) = corpus::populate(&scratch("d02", "requetes"));
    assert_eq!(store.search_index_len().unwrap(), 1_300);
    for i in [0, 37, 499, 999] {
        for key in [
            format!("REF-{}", 10000 + i),
            format!("TASK-{}", 2000 + i),
            format!("#{}", 5000 + i),
        ] {
            let found = hits(&store, &key);
            assert_eq!(found.len(), 1, "{key}");
            let hit = &found[0];
            assert_eq!(hit.kind, HitKind::Note);
            assert_eq!(hit.reference, format!("note-reunion-{i}"));
            assert!(
                hit.snippet
                    .contains(&format!("[{}]", key.trim_start_matches('#'))),
                "{}",
                hit.snippet
            );
        }
    }
    for query in [
        "echean",
        "échéance",
        "rendez-vous",
        "apres-midi",
        "equipe plan",
    ] {
        assert_eq!(hits(&store, query).len(), 50, "{query}");
    }
    assert_eq!(hits(&store, "ref-1000").len(), 10);
    for input in ["", "---", "OR", "plan NOT programme", "pdf \" OR *"] {
        assert!(hits(&store, input).is_empty(), "{input}");
    }
    let filter = Filter {
        project: Some("Boréal".into()),
        from_utc_ms: Some(T0 + DAY),
        to_utc_ms: Some(T0 + DAY),
    };
    for query in ["programme", ""] {
        let found = store.search(query, &filter, 50).unwrap();
        assert_eq!(found.len(), 5);
        assert!(
            found
                .iter()
                .all(|h| h.project == "Boréal" && h.utc_ms == T0 + DAY)
        );
    }
}

#[test]
fn corrections_purge_suppression_et_reconstruction_ne_ressuscitent_rien() {
    let dir = scratch("d02", "corrections");
    let (mut store, mut book) = corpus::populate(&dir);
    let session = sid("reunion-0");
    let in_project = |store: &Store, project: &str| {
        let filter = Filter {
            project: Some(project.into()),
            ..Filter::default()
        };
        store.search("temoin-0-1", &filter, 10).unwrap()
    };
    assert_eq!(in_project(&store, "Atlas").len(), 1);
    let mut rename = edit(session.as_str(), "renommage", 1, "Nouveau bordereau");
    if let Command::Edit { content, .. } = &mut rename {
        content.title = "Arrivage spécial".into();
        content.project = Some(ProjectId::new("Delta").unwrap());
    }
    corpus::write(&mut store, &mut book, rename);
    assert!(in_project(&store, "Atlas").is_empty());
    let updated = in_project(&store, "Delta");
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].project, "Delta");
    let mut part = segment(session.as_str());
    part.revision = RevisionNumber::new(2).unwrap();
    part.text = "Livraison reportée à demain".into();
    store.record_segment(&session, &part).unwrap();
    let check = |store: &Store| {
        for removed in ["dossier 0", "REF-10000", "temoin-0-1"] {
            assert!(hits(store, removed).is_empty(), "{removed}");
        }
        let found = hits(store, "arrivage");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].revision, 2);
        assert_eq!(found[0].title, "Arrivage spécial");
        assert!(hits(store, "bordereau")[0].snippet.contains("[bordereau]"));
        let found = hits(store, "reportee");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, HitKind::Segment);
        assert_eq!(found[0].reference, "S1");
        assert_eq!(found[0].session, session.as_str());
        assert_eq!(found[0].revision, 2);
        assert!(found[0].snippet.contains("[reportée]"));
        assert_eq!(
            found[0].segment_text.as_deref(),
            Some("Livraison reportée à demain")
        );
        assert_eq!(hits(store, "temoin-10-1").len(), 1);
        assert_eq!(store.search_index_len().unwrap(), 1_300);
    };
    check(&store);
    store.rebuild_search_index().unwrap();
    check(&store);

    // Ouvrir la révision corrigée du segment, puis combiner les deux filtres dans l'accueil.
    let mut window = Window::new(store, book);
    window.search("reportee", "[reportée]");
    let header = window.wait_for("Verbatim · Participants · reunion-0 · S1");
    window.click(header);
    window.wait_for("Livraison reportée à demain");
    let filters = window.wait_for("Filtres");
    window.click(filters);
    let project = window.wait_for("Projet exact");
    window.click(project);
    window.search("Atlas", "Aucun résultat");
    window.search("Delta", "[reportée]");
    let from = window.wait_for("AAAA-MM-JJ");
    window.click(from);
    window.search("2026-12-18", "Aucun résultat");
    window.search("2026-12-17", "[reportée]");
    let clear = window.wait_for("Effacer");
    window.click(clear);
    window.wait_for("Rechercher · Ctrl+F");
    let (mut store, book) = window.carnet.shutdown().unwrap();

    store.erase(&session, Erasure::Verbatim, T0 + DAY).unwrap();
    assert!(hits(&store, "reportee").is_empty());
    assert_eq!(hits(&store, "arrivage").len(), 1);
    assert_eq!(store.search_index_len().unwrap(), 1_297);
    store
        .erase(&sid("reunion-10"), Erasure::Session, T0 + DAY)
        .unwrap();
    drop((store, book));
    let (mut store, book) = Store::open(&dir).unwrap();
    assert!(book.is_erased(&sid("reunion-10")));
    store.rebuild_search_index().unwrap();
    assert_eq!(store.search_index_len().unwrap(), 1_293);
    for removed in ["reportee", "temoin-10-1", "REF-10010"] {
        assert!(hits(&store, removed).is_empty(), "{removed}");
    }
    assert_eq!(hits(&store, "arrivage").len(), 1);
    assert_eq!(hits(&store, "temoin-20-1").len(), 1);
    let mut window = Window::new(store, book);
    window.search("REF-10010", "Aucun résultat");
    window.search("reportee", "Aucun résultat");
    let pos = window.search("bordereau", "[bordereau]");
    window.click(pos);
    assert_eq!(window.carnet.title(), Some("Arrivage spécial"));
    assert_eq!(window.carnet.text(), Some("Nouveau bordereau"));
    assert_eq!(
        window.carnet.status(),
        Some(SaveStatus::Saved(RevisionNumber::new(2).unwrap()))
    );
    window.carnet.shutdown();
}

fn shortcut(key: egui::Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }
}

struct Window {
    width: f32,
    ctx: egui::Context,
    carnet: Carnet,
}

impl Window {
    fn new(store: Store, book: Notebook) -> Self {
        let ctx = egui::Context::default();
        let wake = ctx.clone();
        let mut window = Self {
            width: 1100.,
            carnet: Carnet::new(store, book, move || wake.request_repaint()),
            ctx,
        };
        window.frame(vec![shortcut(egui::Key::F)]);
        window
    }

    /// Conserver les textes dont le rectangle est visible, puis tesseller l'image sans écran.
    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width, 720.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = self.ctx.run_ui(input, |ui| self.carnet.frame(ui));
        let mut labels = Vec::new();
        for shape in &output.shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                let rect = text.visual_bounding_rect().intersect(shape.clip_rect);
                if rect.is_positive() {
                    labels.push((text.galley.text().to_owned(), rect.center()));
                }
            }
        }
        let _ = self
            .ctx
            .tessellate(std::mem::take(&mut output.shapes), output.pixels_per_point);
        output.drop_without_applying_deltas();
        labels
    }

    fn click(&mut self, pos: egui::Pos2) {
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
        }
    }

    fn search(&mut self, query: &str, expected: &str) -> egui::Pos2 {
        self.frame(vec![
            shortcut(egui::Key::A),
            egui::Event::Paste(query.into()),
        ]);
        self.wait_for(expected)
    }

    fn wait_for(&mut self, expected: &str) -> egui::Pos2 {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let labels = self.frame(vec![]);
            if let Some((_, pos)) = labels.iter().find(|(text, _)| text.contains(expected)) {
                return *pos;
            }
            assert!(Instant::now() < deadline, "{expected} absent de {labels:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[test]
fn f08_de_la_saisie_au_rendu_des_resultats_sur_mille_notes() {
    let (store, book) = corpus::populate(&scratch("d02", "f08"));
    let mut window = Window::new(store, book);
    let mut samples = Vec::new();
    for i in 0..10 {
        let n = 97 * i;
        let cases = [
            (format!("REF-{}", 10000 + n), format!("[REF-{}]", 10000 + n)),
            ("echean".into(), "[Échéance]".into()),
            (format!("TASK-{}", 2000 + n), format!("[TASK-{}]", 2000 + n)),
            ("rendez-vous".into(), "[rendez-vous]".into()),
            (format!("#{}", 5000 + n), format!("[{}]", 5000 + n)),
            ("apres-midi".into(), "[après-midi]".into()),
            (
                format!("temoin-{}-2", i * 10),
                format!("[témoin-{}-2]", i * 10),
            ),
            ("plan PDF".into(), "[plan] [PDF]".into()),
            ("introuvable".into(), "Aucun résultat".into()),
            ("deploiement".into(), "[Déploiement]".into()),
        ];
        for (query, expected) in cases {
            let start = Instant::now();
            window.search(&query, &expected);
            samples.push(start.elapsed());
        }
    }
    samples.sort_unstable();
    let p95 = samples[(samples.len() * 95).div_ceil(100) - 1];
    eprintln!(
        "F08 · {} requêtes · min {:?} · médiane {:?} · p95 {:?} · max {:?}",
        samples.len(),
        samples[0],
        (samples[samples.len() / 2 - 1] + samples[samples.len() / 2]) / 2,
        p95,
        samples.last().unwrap()
    );
    assert!(p95 < Duration::from_millis(300), "{p95:?}");
    window.carnet.shutdown();
}

#[test]
fn ouvrir_un_resultat_apres_changement_de_note_puis_le_corriger() {
    let (store, book) = Store::open(&scratch("d02", "navigation")).unwrap();
    let mut window = Window::new(store, book);
    window.carnet.new_note();
    let original = window.carnet.open_note().unwrap().clone();
    window
        .carnet
        .edit("Commande\nColis bleu".into(), Instant::now());
    // Changer avant de lire l'accusé de sauvegarde.
    window.carnet.new_note();
    let other = window.carnet.open_note().unwrap().clone();
    window.frame(vec![shortcut(egui::Key::F)]);
    let pos = window.search("bleu", "[bleu]");
    window.click(pos);
    assert_eq!(window.carnet.open_note(), Some(&original));
    assert_eq!(window.carnet.text(), Some("Commande\nColis bleu"));
    window
        .carnet
        .edit("Livraison\nColis vert".into(), Instant::now());
    window.carnet.open(&other);
    window.frame(vec![shortcut(egui::Key::F)]);
    window.search("bleu", "Aucun résultat");
    let pos = window.search("vert", "[vert]");
    window.click(pos);
    assert_eq!(window.carnet.open_note(), Some(&original));
    assert_eq!(window.carnet.title(), Some("Livraison"));
    assert_eq!(window.carnet.text(), Some("Livraison\nColis vert"));
    let (_, book) = window.carnet.shutdown().unwrap();
    assert_eq!(book.current(&original).unwrap().number().get(), 3);
}

#[test]
fn la_fermeture_signale_un_echec_sur_la_note_que_lon_vient_de_quitter() {
    let dir = scratch("d02", "disque-plein");
    common::populate(&dir, &["A", "B"]);
    let (store, book) = Store::open(&dir).unwrap();
    store.limit_size_to_current(0).unwrap();
    let mut window = Window::new(store, book);
    let other = window
        .carnet
        .entries()
        .iter()
        .find(|e| Some(&e.id) != window.carnet.open_note())
        .unwrap()
        .id
        .clone();
    window
        .carnet
        .edit("Colis bleu ".repeat(20_000), Instant::now());
    window.carnet.open(&other);
    assert!(!window.carnet.close_requested());
    window.wait_for("disque plein");
    assert!(matches!(
        window.carnet.closing,
        Some(zveno::ui::Closing::Failed(_))
    ));
    window.carnet.shutdown();
}

#[test]
fn saut_depuis_la_recherche_correction_repli_et_suppression() {
    let dir = scratch("t04", "panneau");
    common::populate(&dir, &["A"]);
    let (mut store, book) = Store::open(&dir).unwrap();
    let mut other = segment("A");
    other.id = carnet_core::SegmentId::new("S2").unwrap();
    other.text = "Hypothèse indépendante".into();
    other.stability = carnet_core::Stability::Hypothesis;
    other.start_ms = 75400;
    store.record_segment(&sid("A"), &other).unwrap();
    let mut window = Window::new(store, book);
    let pos = window.search("MARQ-SEG-A", "Verbatim · Participants · A · S1");
    window.click(pos);
    let pos = window.wait_for("Voir le passage");
    window.click(pos);
    window.wait_for("01:15 · Participants · Provisoire");
    let pos = window.wait_for("Corriger");
    window.click(pos);
    let pos = window.wait_for("Verbatim MARQ-SEG-A entendu.");
    // Le même texte est aussi visible dans l'accueil et dans la ligne de la liste.
    let pos = window
        .frame(vec![])
        .into_iter()
        .filter(|(s, p)| s == "Verbatim MARQ-SEG-A entendu." && p.x > 700.)
        .map(|(_, p)| p)
        .next()
        .unwrap_or(pos);
    window.click(pos);
    window.frame(vec![
        shortcut(egui::Key::A),
        egui::Event::Paste("Plan en mémoire".into()),
    ]);
    let pos = window.wait_for("Valider la correction");
    window.click(pos);
    window.wait_for("Participants · Corrigé");
    let pos = window.wait_for("Replier");
    window.click(pos);
    assert!(!window.carnet.show_verbatim);
    window.carnet.show_transcript(None);
    assert_eq!(
        window.carnet.selected_passage().unwrap().segment.text,
        "Plan en mémoire"
    );
    drop(window.carnet.shutdown());
    let (store, book) = Store::open(&dir).unwrap();
    let mut window = Window::new(store, book);
    let pos = window.search("memoire", "Verbatim · Participants · A · S1");
    window.click(pos);
    let pos = window.wait_for("Voir le passage");
    window.click(pos);
    let pos = window.wait_for("Supprimer…");
    window.click(pos);
    let pos = window.wait_for("Supprimer le passage");
    window.click(pos);
    window.wait_for("Aucun résultat");
    window.wait_for("01:15 · Participants · Provisoire");
    assert!(window.carnet.selected_passage().is_none());
    assert_eq!(window.carnet.passages().len(), 1);
}

#[test]
fn relecture_etroite_preuve_et_version_separee() {
    let dir = scratch("r03", "etroit");
    common::populate(&dir, &["A"]);
    let (store, book) = Store::open(&dir).unwrap();
    let mut window = Window::new(store, book);
    window.width = 480.;
    window.carnet.show_review();
    let pos = window.wait_for("Individuel");
    window.click(pos);
    window.wait_for("Engagements");
    let pos = window.wait_for("Voir 00:00 · v1");
    window.click(pos);
    window.wait_for("00:00 · Participants · v1");
    assert_eq!(
        window
            .carnet
            .selected_passage()
            .unwrap()
            .segment
            .id
            .as_str(),
        "S1"
    );
    let pos = window.wait_for("Replier");
    window.click(pos);
    let pos = window.wait_for("Modifier");
    window.click(pos);
    window.wait_for("Valider l’ajout");
    let pos = window
        .frame(vec![])
        .into_iter()
        .filter(|(s, _)| s == "MARQ-PROP-A")
        .map(|(_, pos)| pos)
        .next_back()
        .unwrap();
    window.click(pos);
    window.frame(vec![
        shortcut(egui::Key::A),
        egui::Event::Paste("Reformulation".into()),
    ]);
    let pos = window.wait_for("Valider l’ajout");
    window.click(pos);
    let pos = window.wait_for("Lecture 1");
    window.click(pos);
    window.wait_for("première lecture");
    window.wait_for("Individuel");
    window.wait_for("Reformulation");
    assert_eq!(window.carnet.text(), Some("MARQ-REV-A"));
    window.carnet.start_export();
    window.wait_for("Reformulation");
    window.carnet.shutdown();
    let (store, book) = Store::open(&dir).unwrap();
    let page = store
        .review_page(&book, &carnet_core::NoteId::new("note-A").unwrap())
        .unwrap();
    assert!(page.accepted().iter().any(|a| a.text() == "Reformulation"));
}
