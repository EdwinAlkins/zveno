//! S04 · Données fictives, transport en mémoire sans accès réseau.
mod common;
use carnet_core::{NoteId, Notebook, SourceRef, synthesis::Selection};
use common::*;
use std::sync::{
    Arc, Barrier,
    atomic::{AtomicUsize, Ordering},
};
use std::time::{Duration, Instant};
use zveno::inference::{
    Budget, Client, ExchangeError, GenerationError, MemorySecrets, Preview, RecordingExchange,
    Secret, SecretStore, Simulation, SynthesisRequest, Transport, TransportError,
};
use zveno::storage::{Ack, ChangePassage, Erasure, Request, Saver, Store};

const RESPONSE: &str = r#"{"propositions":[{"type":"decision","texte":"Décision du double","preuves":[{"source":"S1","revision":1,"extrait":"MARQ-SEG-A"}]}]}"#;

fn setup(name: &str) -> (std::path::PathBuf, Store, Notebook, Selection, Simulation) {
    let dir = scratch("s04", name);
    populate(&dir, &["A"]);
    let (store, book) = Store::open(&dir).unwrap();
    let mut selection = Selection::new(sid("A"), false);
    let s = segment("A");
    selection
        .add(
            "S1",
            SourceRef::Segment {
                segment: s.id,
                revision: s.revision,
            },
        )
        .unwrap();
    let profile = Simulation {
        destination: "https://fictif.invalid/v1".into(),
        model: "double".into(),
        max_input_bytes: 4096,
        micro_euros_per_kb: 100,
    };
    (dir, store, book, selection, profile)
}

fn finish(store: &mut Store, book: &Notebook) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !store.poll_job(book, &sid("A")).unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!store.poll_job(book, &sid("A")).unwrap());
    store.job_message(&sid("A")).unwrap().unwrap()
}

struct Slow {
    stage: Barrier,
    calls: AtomicUsize,
}

impl Slow {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            stage: Barrier::new(2),
            calls: AtomicUsize::new(0),
        })
    }
}

impl Transport for Slow {
    fn send(&self, request: &SynthesisRequest) -> Result<Vec<u8>, TransportError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.stage.wait();
        self.stage.wait();
        assert_eq!(request.destination, "https://fictif.invalid/v1");
        assert!(request.body.contains("MARQ-SEG-A"));
        Ok(RESPONSE.as_bytes().to_vec())
    }
}

#[test]
fn refus_double_clic_reponse_ancienne_et_application_unique() {
    let (_, mut store, book, selection, profile) = setup("ancien");
    let slow = Slow::new();
    let preview = || Preview::prepare(&store, &selection, &profile).unwrap();
    let (one, two, three) = (preview(), preview(), preview());
    one.refuse();
    assert_eq!(slow.calls.load(Ordering::SeqCst), 0);
    store
        .start_job(two, &selection, &profile, slow.clone())
        .unwrap();
    slow.stage.wait();
    assert_eq!(
        store.start_job(three, &selection, &profile, slow.clone()),
        Err(GenerationError::AlreadyRunning)
    );
    let s = segment("A");
    store
        .change_passage(&ChangePassage {
            session: sid("A"),
            id: s.id,
            expected: s.revision,
            text: Some("Correction hors génération".into()),
        })
        .unwrap();
    slow.stage.wait();
    assert!(finish(&mut store, &book).contains("1 à relire"));
    let page = store
        .review_page(&book, &NoteId::new("note-A").unwrap())
        .unwrap();
    assert_eq!(page.items.len(), 3);
    assert_eq!(
        page.items.iter().filter(|i| i.current().is_none()).count(),
        2
    );
    assert_eq!(slow.calls.load(Ordering::SeqCst), 1);
    assert_eq!(page.original, "MARQ-REV-A");
}

#[test]
fn annuler_effacer_ou_perdre_le_processus_pendant_la_requete() {
    for mode in ["annulation", "purge", "seance", "crash", "passage"] {
        let (dir, mut store, book, selection, profile) = setup(mode);
        let slow = Slow::new();
        let preview = Preview::prepare(&store, &selection, &profile).unwrap();
        store
            .start_job(preview, &selection, &profile, slow.clone())
            .unwrap();
        slow.stage.wait();
        match mode {
            "seance" => {
                store.erase(&sid("A"), Erasure::Session, T0).unwrap();
            }
            "purge" => {
                store.erase(&sid("A"), Erasure::Verbatim, T0).unwrap();
            }
            "passage" => {
                let s = segment("A");
                store
                    .change_passage(&ChangePassage {
                        session: sid("A"),
                        id: s.id,
                        expected: s.revision,
                        text: None,
                    })
                    .unwrap();
            }
            "annulation" => assert!(store.cancel_job(&sid("A")).unwrap()),
            _ => {}
        }
        drop((store, book));
        let (mut store, book) = Store::open(&dir).unwrap();
        slow.stage.wait();
        assert!(!store.poll_job(&book, &sid("A")).unwrap());
        assert_eq!(slow.calls.load(Ordering::SeqCst), 1);
        assert!(
            store
                .load_proposals(&sid("A"))
                .unwrap()
                .iter()
                .all(|p| p.text() != "Décision du double")
        );
        let message = store.job_message(&sid("A")).unwrap();
        match mode {
            "annulation" => assert!(message.unwrap().contains("annulée")),
            "crash" => assert!(message.unwrap().contains("coût incertain")),
            _ => {
                assert!(message.is_none());
                assert!(!raw_contains(&dir, "MARQ-SEG-A"));
            }
        }
    }
}

#[test]
fn erreurs_sans_renvoi_ni_secret_dans_la_base() {
    let (dir, mut store, book, selection, profile) = setup("erreurs");
    for (exchange, expected) in [
        (RecordingExchange::new(401, "MARQ-REPONSE", None), "401"),
        (
            RecordingExchange::new(429, "MARQ-REPONSE", None).with_retry_after(37),
            "37 s",
        ),
        (
            RecordingExchange::failing(ExchangeError::Interrupted),
            "coût incertain",
        ),
        (
            RecordingExchange::failing(ExchangeError::NotSent),
            "rien envoyé",
        ),
        (
            RecordingExchange::new(307, "MARQ-REPONSE", None),
            "Redirection refusée",
        ),
        (
            RecordingExchange::new(200, "MARQ-REPONSE", None),
            "non exploitable",
        ),
    ] {
        let mut client = Arc::new(Client::new(
            vec!["fictif.invalid".into()],
            MemorySecrets::new(Some("FAUX-SECRET")),
            Budget::new(5000),
            exchange,
        ));
        let preview = Preview::prepare(&store, &selection, &profile).unwrap();
        store
            .start_job(preview, &selection, &profile, client.clone())
            .unwrap();
        let message = finish(&mut store, &book);
        assert!(message.contains(expected), "{message}");
        assert_eq!(client.exchange().calls(), 1);
        if expected == "401" {
            Arc::get_mut(&mut client)
                .unwrap()
                .replace_secret(Secret::new("NOUVEAU-TEST"))
                .unwrap();
            assert_eq!(client.secrets().read().unwrap().expose(), b"NOUVEAU-TEST");
            assert_eq!(client.exchange().calls(), 1);
        }
    }
    assert_eq!(store.inventory(&sid("A")).unwrap().proposals, 2);
    for marker in [
        "FAUX-SECRET",
        "NOUVEAU-TEST",
        "MARQ-REPONSE",
        "https://fictif.invalid",
    ] {
        assert!(!raw_contains(&dir, marker));
    }
}

#[test]
fn ecrivain_disponible_et_relecture_apres_arrivee_du_travail() {
    let (_, mut store, book, selection, profile) = setup("ecrivain");
    let slow = Slow::new();
    let preview = Preview::prepare(&store, &selection, &profile).unwrap();
    store
        .start_job(preview, &selection, &profile, slow.clone())
        .unwrap();
    slow.stage.wait();
    let (saver, acks) = Saver::spawn(store, book, || {});
    let note = NoteId::new("note-A").unwrap();
    assert_eq!(
        apply(&saver, &acks, edit("A", "e-3", 2, "Saisie plus récente")),
        Ok(3)
    );
    saver.send(Request::Timeline(sid("A"))).unwrap();
    assert!(matches!(
        acks.recv().unwrap(),
        Ack::Timeline { result: Ok(_), .. }
    ));
    slow.stage.wait();
    assert!(matches!(
        acks.recv_timeout(Duration::from_secs(5)).unwrap(),
        Ack::JobChanged { result: Ok(()), .. }
    ));
    saver.send(Request::ReadReview(note)).unwrap();
    let Ack::Review {
        result: Ok(page), ..
    } = acks.recv().unwrap()
    else {
        panic!()
    };
    assert_eq!(page.original, "Saisie plus récente");
    assert_eq!(page.items.len(), 3);
    assert!(page.job.as_ref().unwrap().contains("1 à relire"));
    assert!(!page.running);
    saver.close();
}

#[test]
fn verbatim_malgre_les_accuses_non_lus_de_deux_commandes() {
    verbatim_sans_lecteur("accuses-commandes", false);
}

#[test]
fn verbatim_malgre_les_accuses_non_lus_en_fin_de_synthese() {
    verbatim_sans_lecteur("accuses-synthese", true);
}

fn verbatim_sans_lecteur(name: &str, synthesis: bool) {
    use std::sync::mpsc;
    use zveno::speech::Final;
    use zveno::storage::SendError;

    let (dir, mut store, book, selection, profile) = setup(name);
    let slow = Slow::new();
    if synthesis {
        let preview = Preview::prepare(&store, &selection, &profile).unwrap();
        store
            .start_job(preview, &selection, &profile, slow.clone())
            .unwrap();
        slow.stage.wait();
    }

    let timeout = Duration::from_secs(3);
    let (wake, wakes) = mpsc::channel();
    let (saver, acks) = Saver::with_capacity(store, book, 1, move || wake.send(()).unwrap());
    // Laisser le premier accusé dans la file. Le réveil atteste que l'écrivain l'a publié.
    saver.send(Request::Timeline(sid("A"))).unwrap();
    wakes.recv_timeout(timeout).unwrap();
    if synthesis {
        slow.stage.wait();
    } else {
        saver
            .send(Request::Apply(edit("A", "modification", 2, "Saisie")))
            .unwrap();
    }
    // Observer le second commit directement en lecture seule, sans vider les accusés.
    let reader = rusqlite::Connection::open_with_flags(
        dir.join("carnet.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .unwrap();
    let committed = if synthesis {
        "SELECT EXISTS(SELECT 1 FROM synthesis_jobs WHERE message LIKE '%à relire%')"
    } else {
        "SELECT EXISTS(SELECT 1 FROM revisions WHERE number=3)"
    };
    let deadline = Instant::now() + timeout;
    while !reader
        .query_row(committed, [], |row| row.get::<_, bool>(0))
        .unwrap()
    {
        assert!(Instant::now() < deadline, "second commit attendu");
        std::thread::sleep(Duration::from_millis(2));
    }
    drop(reader);
    let mut item = Final {
        session: sid("A"),
        segment: segment("A"),
        end_ms: 2_000,
    };
    item.segment.id = carnet_core::SegmentId::new("S2").unwrap();
    item.segment.start_ms = 1_000;
    let (reply, written) = mpsc::sync_channel(1);
    saver
        .send(Request::Voice {
            items: vec![item.clone()],
            notes: vec![],
            reply,
        })
        .unwrap();
    let written = written
        .recv_timeout(timeout)
        .expect("verbatim bloqué par les accusés");
    assert!(written.failed.is_none());
    assert_eq!(written.saved, [item.clone()]);
    if !synthesis {
        assert!(matches!(
            saver.send(Request::ReadRemote),
            Err(SendError::Full(_))
        ));
    }

    // La fermeture doit aussi aboutir avant la reprise de la lecture.
    let (closed, done) = mpsc::sync_channel(1);
    let close = std::thread::spawn(move || {
        drop(saver.close());
        closed.send(()).unwrap();
    });
    done.recv_timeout(timeout)
        .expect("fermeture bloquée par les accusés");
    close.join().unwrap();
    assert!(matches!(
        acks.recv().unwrap(),
        Ack::Timeline { result: Ok(_), .. }
    ));
    let second = acks.recv().unwrap();
    if synthesis {
        assert!(matches!(second, Ack::JobChanged { result: Ok(()), .. }));
    } else {
        assert!(matches!(second, Ack::Command { result: Ok(_), .. }));
    }
    assert!(acks.recv().is_err());
    let (store, _) = Store::open(&dir).unwrap();
    let transcript = store.load_transcript(&item.session).unwrap();
    assert_eq!(transcript.current(&item.segment.id), Some(&item.segment));
}

/// Séance fictive S05 : trois passages dont une hypothèse, un passage révisé, et une note
/// avec un bloc privé, un bloc vide et un bloc partageable.
fn seance_s05(name: &str) -> (Store, Notebook) {
    use carnet_core::{
        AuthorId, Block, BlockId, Command, CommandId, Content, NoteDate, RevisionNumber, Segment,
        SegmentId, Stability, Track, Visibility,
    };
    let dir = scratch("s05", name);
    let (mut store, book) = Store::open(&dir).unwrap();
    store.begin_session(&sid("A"), T0).unwrap();
    let passage = |id: &str, revision: u64, start_ms: u64, stability, text: &str| Segment {
        id: SegmentId::new(id).unwrap(),
        revision: RevisionNumber::new(revision).unwrap(),
        track: Track::Microphone,
        start_ms,
        stability,
        text: text.into(),
    };
    for s in [
        passage("tardif", 1, 9_000, Stability::Final, "Je prépare le jeu."),
        passage("tot", 1, 1_000, Stability::Final, "On garde le sondage."),
        passage(
            "tot",
            2,
            1_000,
            Stability::Final,
            "Finalement on garde le sondage.",
        ),
        passage("hypothese", 1, 5_000, Stability::Hypothesis, "Peut-être."),
    ] {
        store.record_segment(&sid("A"), &s).unwrap();
    }
    let block = |id: &str, text: &str, visibility| Block {
        id: BlockId::new(id).unwrap(),
        text: text.into(),
        visibility,
    };
    let (saver, acks) = Saver::spawn(store, book, || {});
    apply(
        &saver,
        &acks,
        Command::Create {
            id: CommandId::new("c-sel").unwrap(),
            session: sid("A"),
            note: NoteId::new("note-A").unwrap(),
            date: NoteDate::new(T0, 60, "Europe/Paris").unwrap(),
            author: AuthorId::new("moi").unwrap(),
            content: Content {
                title: "Réunion fictive".into(),
                project: None,
                blocks: vec![
                    block("prive", "MARQ-PRIVE", Visibility::Private),
                    block("vide", "  ", Visibility::Shareable),
                    block("partage", "Décisions à relire.", Visibility::Shareable),
                ],
            },
        },
    )
    .unwrap();
    let (mut store, book) = saver.close();
    store.end_session(&sid("A"), T0 + 60_000).unwrap();
    (store, book)
}

#[test]
fn selection_de_seance_notes_partageables_puis_passages_definitifs_dans_l_ordre() {
    let (store, book) = seance_s05("selection");
    let selection = store
        .session_selection(&book, &sid("A"), &NoteId::new("note-A").unwrap())
        .unwrap();
    let labels: Vec<_> = selection.entries().map(|(label, _)| label).collect();
    assert_eq!(labels, ["N0001", "P00001", "P00002"]);
    let profile = Simulation {
        destination: zveno::inference::LOCAL_DESTINATION.into(),
        model: "local".into(),
        max_input_bytes: 16 * 1024,
        micro_euros_per_kb: 0,
    };
    let preview = Preview::prepare(&store, &selection, &profile).unwrap();
    assert_eq!(
        preview.parts(),
        [
            "[N0001 v1] Décisions à relire.\n[P00001 v2] Finalement on garde le sondage.\n[P00002 v1] Je prépare le jeu.\n"
        ]
    );
    assert_eq!(preview.estimated_micro_euros(), 0);
    assert!(!preview.parts()[0].contains("MARQ-PRIVE"));
}

#[test]
fn synthese_locale_apercu_puis_confirmation_par_l_ecrivain() {
    use std::os::unix::fs::PermissionsExt;
    use zveno::inference::{LocalConfig, LocalTransport};
    let (store, book) = seance_s05("confirmation");
    let dir = scratch("s05", "moteur");
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("moteur");
    // Faux moteur : lit une fenêtre et cite le passage 2 (premier passage après la note).
    std::fs::write(
        &program,
        "#!/bin/sh\nprintf '1\\t1\\t1\\tready\\n'\nwhile read n; do head -c \"$n\" >/dev/null; printf '5\\t5\\t5\\t{\"propositions\":[{\"type\":\"decision\",\"texte\":\"Garder le sondage\",\"preuves\":[2]}]}\\n'; done\n",
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let transport = Arc::new(LocalTransport::new(LocalConfig {
        gpu_program: None,
        program,
        model: dir.join("modele.gguf"),
        gpu: false,
    }));
    // Au minimum de capacité, un refus doit rendre la place réservée pour la fin.
    let (saver, acks) = Saver::with_capacity(store, book, 1, || {});
    let note = NoteId::new("note-A").unwrap();
    // Confirmer sans aperçu ne démarre rien.
    saver
        .send(Request::ConfirmSynthesis {
            session: sid("A"),
            engine: zveno::storage::Engine::Local(transport.clone()),
        })
        .unwrap();
    match acks.recv_timeout(Duration::from_secs(10)).unwrap() {
        Ack::JobChanged { result, .. } => assert!(result.is_err()),
        other => panic!("{other:?}"),
    }
    saver
        .send(Request::PrepareSynthesis {
            session: sid("A"),
            note: note.clone(),
            profile: transport.profile(),
        })
        .unwrap();
    match acks.recv_timeout(Duration::from_secs(10)).unwrap() {
        Ack::SynthesisPreview { result, .. } => {
            let preview = result.unwrap();
            assert_eq!(preview.sources, 3);
            assert_eq!(preview.estimated_micro_euros, 0);
            assert!(!preview.text.contains("MARQ-PRIVE"));
        }
        other => panic!("{other:?}"),
    }
    saver
        .send(Request::ConfirmSynthesis {
            session: sid("A"),
            engine: zveno::storage::Engine::Local(transport),
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut changes = 0;
    while changes < 2 {
        assert!(Instant::now() < deadline, "synthèse locale bloquée");
        if let Ok(Ack::JobChanged { result, .. }) = acks.recv_timeout(Duration::from_millis(100)) {
            result.unwrap();
            changes += 1;
        }
    }
    let (store, _) = saver.close();
    let proposals = store.load_proposals(&sid("A")).unwrap();
    assert_eq!(proposals.len(), 1);
    assert!(
        store
            .job_message(&sid("A"))
            .unwrap()
            .unwrap()
            .contains("1 à relire")
    );
}

#[test]
fn voie_distante_consentement_limite_et_tokens_du_mois() {
    use zveno::inference::{RemoteConfig, RemoteTransport};
    use zveno::storage::{Engine, RemoteSettings};
    let (store, book) = seance_s05("distante");
    let (saver, acks) = Saver::spawn(store, book, || {});
    let next = || acks.recv_timeout(Duration::from_secs(10)).unwrap();
    let config = RemoteConfig {
        base_url: "https://fournisseur.invalid/v1".into(),
        model: "modele-fictif".into(),
    };
    let endpoint = config.endpoint().unwrap();
    let settings = |consent| RemoteSettings {
        config: config.clone(),
        monthly_tokens: 100_000,
        consent,
    };
    let profile = Simulation {
        destination: endpoint.clone(),
        model: "modele-fictif".into(),
        max_input_bytes: 4 * 1024 * 1024,
        micro_euros_per_kb: 0,
    };
    let reply = serde_json::json!({
        "choices": [{"message": {"content": "{\"propositions\":[{\"type\":\"decision\",\"texte\":\"Garder le sondage\",\"preuves\":[2]}]}"}}],
        "usage": {"total_tokens": 1234},
    })
    .to_string();
    let calls = Arc::new(AtomicUsize::new(0));
    let engine = |calls: Arc<AtomicUsize>, reply: String| {
        Engine::Remote(Box::new(move |config, gauge| {
            calls.fetch_add(1, Ordering::SeqCst);
            Arc::new(RemoteTransport::new(
                config,
                MemorySecrets::new(Some("cle-fictive")),
                RecordingExchange::new(200, reply.into_bytes(), None),
                gauge,
            ))
        }))
    };
    let prepare = |saver: &Saver| {
        saver
            .send(Request::PrepareSynthesis {
                session: sid("A"),
                note: NoteId::new("note-A").unwrap(),
                profile: profile.clone(),
            })
            .unwrap();
    };
    // Sans consentement, la voie distante reste fermée et le transport n'est pas construit.
    saver
        .send(Request::SaveRemoteSettings(settings(false)))
        .unwrap();
    match next() {
        Ack::Remote { result } => assert_eq!(result.unwrap(), (Some(settings(false)), 0)),
        other => panic!("{other:?}"),
    }
    prepare(&saver);
    assert!(matches!(
        next(),
        Ack::SynthesisPreview { result: Ok(_), .. }
    ));
    saver
        .send(Request::ConfirmSynthesis {
            session: sid("A"),
            engine: engine(calls.clone(), reply.clone()),
        })
        .unwrap();
    match next() {
        Ack::JobChanged { result, .. } => assert!(result.unwrap_err().contains("consentement")),
        other => panic!("{other:?}"),
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // Consentement donné : envoi, proposition validée, tokens annoncés comptés pour le mois.
    saver
        .send(Request::SaveRemoteSettings(settings(true)))
        .unwrap();
    assert!(matches!(next(), Ack::Remote { result: Ok((Some(s), 0)) } if s.consent));
    prepare(&saver);
    assert!(matches!(
        next(),
        Ack::SynthesisPreview { result: Ok(_), .. }
    ));
    saver
        .send(Request::ConfirmSynthesis {
            session: sid("A"),
            engine: engine(calls.clone(), reply.clone()),
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut changes = 0;
    while changes < 2 {
        assert!(Instant::now() < deadline, "synthèse distante bloquée");
        if let Ok(Ack::JobChanged { result, .. }) = acks.recv_timeout(Duration::from_millis(100)) {
            result.unwrap();
            changes += 1;
        }
    }
    saver.send(Request::ReadRemote).unwrap();
    match next() {
        Ack::Remote { result } => assert_eq!(result.unwrap().1, 1234),
        other => panic!("{other:?}"),
    }
    // L'interface décoche la case quand le modèle change : le nouveau réglage est fermé.
    let mut other = settings(false);
    other.config.model = "autre-modele".into();
    saver.send(Request::SaveRemoteSettings(other)).unwrap();
    match next() {
        Ack::Remote { result } => assert!(!result.unwrap().0.unwrap().consent),
        other => panic!("{other:?}"),
    }
    let (store, _) = saver.close();
    assert_eq!(store.load_proposals(&sid("A")).unwrap().len(), 1);
    assert!(
        store
            .job_message(&sid("A"))
            .unwrap()
            .unwrap()
            .contains("1 à relire")
    );
}

#[test]
fn rattrapage_ne_lit_que_la_periode_demandee() {
    use carnet_core::{RevisionNumber, Segment, SegmentId, Stability, Track};
    let dir = scratch("l01", "periode");
    let (mut store, _book) = Store::open(&dir).unwrap();
    store.begin_session(&sid("A"), T0).unwrap();
    let passage = |id: &str, revision: u64, minute: u64, stability, text: &str| Segment {
        id: SegmentId::new(id).unwrap(),
        revision: RevisionNumber::new(revision).unwrap(),
        track: Track::Output,
        start_ms: minute * 60_000,
        stability,
        text: text.into(),
    };
    for s in [
        passage("ancien", 1, 2, Stability::Final, "Hors période."),
        passage("milieu", 1, 15, Stability::Final, "Avant correction."),
        passage("milieu", 2, 15, Stability::Final, "Après correction."),
        passage("brouillon", 1, 18, Stability::Hypothesis, "Pas encore sûr."),
        passage("dernier", 1, 22, Stability::Final, "Dernière phrase."),
    ] {
        store.record_segment(&sid("A"), &s).unwrap();
    }
    let got = store.recent_passages(&sid("A"), 10).unwrap();
    assert_eq!(
        got,
        [
            (15 * 60_000, "Après correction.".to_owned()),
            (22 * 60_000, "Dernière phrase.".to_owned())
        ]
    );
    assert!(store.recent_passages(&sid("B"), 10).unwrap().is_empty());
}

#[test]
fn preferences_du_poste_relues_apres_reouverture() {
    let dir = scratch("b04", "preferences");
    let (mut store, _) = Store::open(&dir).unwrap();
    assert_eq!(store.preference("message_participants").unwrap(), None);
    store
        .set_preference("message_participants", "Je note avec un outil local.")
        .unwrap();
    store.set_preference("acceleration", "cpu").unwrap();
    store.set_preference("acceleration", "gpu").unwrap();
    drop(store);
    let (store, _) = Store::open(&dir).unwrap();
    assert_eq!(
        store.preference("message_participants").unwrap().as_deref(),
        Some("Je note avec un outil local.")
    );
    assert_eq!(
        store.preference("acceleration").unwrap().as_deref(),
        Some("gpu")
    );
}

#[test]
fn gabarits_retenus_par_reunion_relus_par_prefixe() {
    let dir = scratch("l04", "gabarits");
    let (mut store, _) = Store::open(&dir).unwrap();
    store.set_preference("gabarit_defaut", "libre").unwrap();
    store
        .set_preference("gabarit_reunion:hebdo-atlas@fictif", "technique")
        .unwrap();
    store
        .set_preference("gabarit_reunion:point-equipe@fictif", "individuel")
        .unwrap();
    let mut found = store.preferences_with("gabarit_reunion:").unwrap();
    found.sort();
    assert_eq!(
        found,
        [
            ("hebdo-atlas@fictif".to_owned(), "technique".to_owned()),
            ("point-equipe@fictif".to_owned(), "individuel".to_owned()),
        ]
    );
    // Un préfixe contenant les jokers de LIKE ne déborde pas.
    assert!(store.preferences_with("gabarit_%").unwrap().is_empty());
    for t in carnet_core::templates::Template::ALL {
        assert_eq!(carnet_core::templates::Template::from_key(t.key()), Some(t));
    }
}

#[test]
fn question_sur_toutes_les_reunions_lit_le_verbatim_seulement() {
    use carnet_core::{RevisionNumber, Segment, SegmentId, Stability, Track};
    let dir = scratch("l06", "corpus");
    let (mut store, _book) = Store::open(&dir).unwrap();
    let passage = |id: &str, text: &str| Segment {
        id: SegmentId::new(id).unwrap(),
        revision: RevisionNumber::new(1).unwrap(),
        track: Track::Output,
        start_ms: 60_000,
        stability: Stability::Final,
        text: text.into(),
    };
    store.begin_session(&sid("A"), T0).unwrap();
    store
        .record_segment(&sid("A"), &passage("S1", "Pour Atlas on garde le sondage."))
        .unwrap();
    store.begin_session(&sid("B"), T0 + 86_400_000).unwrap();
    store
        .record_segment(&sid("B"), &passage("S1", "Le budget du salon est validé."))
        .unwrap();
    store
        .record_segment(
            &sid("B"),
            &passage("S2", "Atlas passe en production lundi."),
        )
        .unwrap();
    let got = store
        .corpus_passages("Qu'a-t-on décidé sur Atlas ?", 40)
        .unwrap();
    let mut texts: Vec<&str> = got.iter().map(|p| p.text.as_str()).collect();
    texts.sort();
    assert_eq!(
        texts,
        [
            "Atlas passe en production lundi.",
            "Pour Atlas on garde le sondage."
        ]
    );
    // Mots trop courts seuls : aucune requête, aucune lecture.
    assert!(store.corpus_passages("on a dit ?", 40).unwrap().is_empty());
    assert_eq!(
        zveno::storage::corpus_query("Le \"budget\" d'Atlas").as_deref(),
        Some("\"budget\" OR \"atlas\"")
    );
}

#[test]
fn retrait_entre_deux_fenetres() {
    use std::sync::mpsc;
    use zveno::inference::{Exchange, HttpRequest, HttpResponse, RemoteConfig, RemoteTransport};
    use zveno::storage::{Engine, RemoteSettings};
    struct Provider(Arc<Slow>, mpsc::Sender<()>);
    impl Exchange for Provider {
        fn post(&self, _: &HttpRequest<'_>) -> Result<HttpResponse, ExchangeError> {
            if self.0.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                self.0.stage.wait();
                self.0.stage.wait();
            }
            Ok(HttpResponse {status:200,retry_after_s:None,usage_micro_euros:None,
                body:serde_json::json!({"choices":[{"message":{"content":"{\"propositions\":[]}"}}],"usage":{"total_tokens":12}}).to_string().into_bytes()})
        }
    }
    impl Drop for Provider {
        fn drop(&mut self) {
            let _ = self.1.send(());
        }
    }
    for mode in [
        "purge",
        "seance",
        "passage",
        "annulation",
        "retrait",
        "fermeture",
        "normal",
    ] {
        let (dir, mut store, book, _, mut profile) = setup(&format!("fenetres-{mode}"));
        for i in 2..=201 {
            let mut s = segment("A");
            s.id = carnet_core::SegmentId::new(format!("S{i}")).unwrap();
            store.record_segment(&sid("A"), &s).unwrap();
        }
        let mut settings = RemoteSettings {
            config: RemoteConfig {
                base_url: profile.destination.clone(),
                model: profile.model.clone(),
            },
            monthly_tokens: 100_000,
            consent: true,
        };
        store.save_remote_settings(&settings, 1).unwrap();
        profile.destination = settings.config.endpoint().unwrap();
        profile.max_input_bytes = 1_000_000;
        let shown = store
            .prepare_synthesis(&book, &sid("A"), &NoteId::new("note-A").unwrap(), profile)
            .unwrap();
        assert!(shown.estimated_tokens > zveno::inference::estimate(&shown.text));
        let slow = Slow::new();
        let (done, wait) = mpsc::channel();
        let provider = Provider(slow.clone(), done);
        let (saver, acks) = Saver::spawn(store, book, || {});
        saver
            .send(Request::ConfirmSynthesis {
                session: sid("A"),
                engine: Engine::Remote(Box::new(move |config, gauge| {
                    Arc::new(RemoteTransport::new(
                        config,
                        MemorySecrets::new(Some("fictif")),
                        provider,
                        gauge,
                    ))
                })),
            })
            .unwrap();
        let ack = || acks.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(ack(), Ack::JobChanged { result: Ok(()), .. }));
        slow.stage.wait();
        match mode {
            "purge" | "seance" => {
                erase(
                    &saver,
                    &acks,
                    "A",
                    if mode == "purge" {
                        Erasure::Verbatim
                    } else {
                        Erasure::Session
                    },
                )
                .unwrap();
            }
            "annulation" => {
                saver.send(Request::CancelJob(sid("A"))).unwrap();
                assert!(matches!(ack(), Ack::JobChanged { result: Ok(()), .. }));
            }
            "passage" => {
                let s = segment("A");
                saver
                    .send(Request::ChangePassage(ChangePassage {
                        session: sid("A"),
                        id: s.id,
                        expected: s.revision,
                        text: None,
                    }))
                    .unwrap();
                assert!(matches!(ack(), Ack::PassageChanged { result: Ok(()), .. }));
            }
            "retrait" => {
                settings.consent = false;
                saver.send(Request::SaveRemoteSettings(settings)).unwrap();
                assert!(matches!(ack(), Ack::Remote { result: Ok(_) }));
            }
            _ => {}
        }
        if mode == "fermeture" {
            drop(saver);
        }
        slow.stage.wait();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            slow.calls.load(Ordering::SeqCst),
            if mode == "normal" { 2 } else { 1 },
            "{mode} {dir:?}"
        );
        if mode == "fermeture" {
            let (store, _) = Store::open(&dir).unwrap();
            assert!(
                store.tokens_this_month().unwrap() > 12,
                "estimation conservée en vol"
            );
        }
        if mode == "normal" {
            assert!(matches!(ack(), Ack::JobChanged { result: Ok(()), .. }));
        }
    }
}

#[test]
fn suppression_invalide_les_lectures_deja_livrees() {
    use zveno::inference::{Assistant, RemoteConfig, RemoteTransport};
    use zveno::storage::RemoteSettings;
    let (_, mut store, book, _, _) = setup("assistant");
    let config = RemoteConfig {
        base_url: "https://fictif.invalid".into(),
        model: "test".into(),
    };
    store
        .save_remote_settings(
            &RemoteSettings {
                config: config.clone(),
                consent: true,
                monthly_tokens: 100_000,
            },
            1,
        )
        .unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    let next = || acks.recv_timeout(Duration::from_secs(3)).unwrap();
    saver
        .send(Request::Recent {
            session: sid("A"),
            minutes: 10,
            remote: Some(config),
        })
        .unwrap();
    let Ack::Recent {
        result: Ok(_),
        remote: Some((config, gauge)),
        ..
    } = next()
    else {
        panic!()
    };
    saver
        .send(Request::Corpus {
            question: "Verbatim".into(),
        })
        .unwrap();
    let Ack::Corpus {
        result: Ok(passages),
        stop,
        ..
    } = next()
    else {
        panic!()
    };
    assert_eq!(passages.len(), 1);
    erase(&saver, &acks, "A", Erasure::Session).unwrap();
    assert!(stop.cancelled());
    let exchange = RecordingExchange::new(200, b"{}".to_vec(), None);
    let engine = RemoteTransport::new(config, MemorySecrets::new(Some("fictif")), exchange, gauge);
    assert_eq!(
        engine.catch_up(&["test".into()]),
        Err(TransportError::Interrupted)
    );
    assert_eq!(
        engine.ask("?", &["test".into()]),
        Err(TransportError::Interrupted)
    );
}

#[test]
fn plafond_commun_aux_appels_concurrents() {
    use zveno::inference::{
        Assistant, Exchange, HttpRequest, HttpResponse, RemoteConfig, RemoteTransport,
    };
    use zveno::storage::RemoteSettings;
    struct Hold(Arc<Slow>);
    impl Exchange for Hold {
        fn post(&self, _: &HttpRequest<'_>) -> Result<HttpResponse, ExchangeError> {
            if self.0.calls.fetch_add(1, Ordering::SeqCst) == 0 {
                self.0.stage.wait();
                self.0.stage.wait();
            }
            Ok(HttpResponse{retry_after_s:None,status:200,body:serde_json::json!({"choices":[{"message":{"content":"{\"resume\":\"ok\",\"points\":[]}"}}]}).to_string().into_bytes(),usage_micro_euros:None})
        }
    }
    let (dir, mut store, book, _, _) = setup("quota");
    let config = RemoteConfig {
        base_url: "https://fictif.invalid".into(),
        model: "test".into(),
    };
    store
        .save_remote_settings(
            &RemoteSettings {
                config: config.clone(),
                consent: true,
                monthly_tokens: 100_000,
            },
            1,
        )
        .unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    let slow = Slow::new();
    let engine = || {
        saver
            .send(Request::Recent {
                session: sid("A"),
                minutes: 10,
                remote: Some(config.clone()),
            })
            .unwrap();
        let Ack::Recent {
            result: Ok(_),
            remote: Some((c, gauge)),
            ..
        } = acks.recv_timeout(Duration::from_secs(3)).unwrap()
        else {
            panic!()
        };
        RemoteTransport::new(
            c,
            MemorySecrets::new(Some("fictif")),
            Hold(slow.clone()),
            gauge,
        )
    };
    let (a, b, c) = (engine(), engine(), engine());
    let text = |n: usize| {
        ["x".repeat(
            (n - 2048) * 3
                - "Transcription :\n[1] \n".len()
                - zveno::inference::catchup_instruction().len(),
        )]
    };
    let first = std::thread::spawn(move || a.catch_up(&text(70_000)));
    slow.stage.wait();
    let second = b.catch_up(&text(60_000));
    let third = c.catch_up(&text(10_000));
    slow.stage.wait();
    first.join().unwrap().unwrap();
    assert!(matches!(second, Err(TransportError::TokenLimit { .. })));
    third.unwrap();
    assert_eq!(slow.calls.load(Ordering::SeqCst), 2);
    drop(saver);
    let (store, _) = Store::open(&dir).unwrap();
    assert_eq!(store.tokens_this_month().unwrap(), 80_000);
    assert_eq!(store.token_balance().unwrap().uncertain, 80_000);
}
