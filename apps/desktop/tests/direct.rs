//! L03 · Propositions au fil d'une réunion fictive, sans micro. Le moteur est un double, sauf
//! l'essai ignoré qui demande le vrai modèle local.
mod common;
use carnet_core::{Notebook, RevisionNumber, Segment, SegmentId, Stability, Track};
use common::*;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zveno::inference::{
    LOCAL_DESTINATION, Simulation, SynthesisRequest, Transport, TransportError,
};
use zveno::storage::{LiveStage, LiveState, Store};

/// Cite la première ligne qui contient « on garde », avec le texte prévu.
#[derive(Default)]
struct Engine {
    bodies: Mutex<Vec<String>>,
    reply: Mutex<String>,
}

impl Transport for Engine {
    fn send(&self, request: &SynthesisRequest) -> Result<Vec<u8>, TransportError> {
        self.bodies.lock().unwrap().push(request.body.clone());
        let line = request.body.lines().find(|l| l.contains("on garde"));
        let Some(line) = line else {
            return Ok(br#"{"propositions":[]}"#.to_vec());
        };
        let (head, text) = line.split_once("] ").unwrap();
        let label = head[1..].split(' ').next().unwrap();
        Ok(format!(
            r#"{{"propositions":[{{"type":"decision","texte":"{}","preuves":[{{"source":"{label}","revision":1,"extrait":"{text}"}}]}}]}}"#,
            self.reply.lock().unwrap()
        )
        .into_bytes())
    }
}

fn profile(destination: &str) -> Simulation {
    Simulation {
        destination: destination.into(),
        model: "double".into(),
        max_input_bytes: 64 * 1024,
        micro_euros_per_kb: 0,
    }
}

fn say(store: &mut Store, n: u64, text: &str) {
    let segment = Segment {
        id: SegmentId::new(format!("p{n:04}")).unwrap(),
        revision: RevisionNumber::FIRST,
        track: Track::Output,
        start_ms: n * 10_000,
        stability: Stability::Final,
        text: text.into(),
    };
    store.record_segment(&sid("A"), &segment).unwrap();
}

fn step(store: &mut Store, book: &Notebook, engine: &Arc<Engine>, stage: LiveStage) -> LiveState {
    let state = store
        .live_step(
            book,
            &sid("A"),
            stage,
            &profile(LOCAL_DESTINATION),
            engine.clone(),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while store.running(&sid("A")) {
        assert!(Instant::now() < deadline);
        store.poll_job(book, &sid("A")).unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    state
}

fn meeting(name: &str) -> (Store, Notebook, Arc<Engine>) {
    let (mut store, book) = Store::open(&scratch("l03", name)).unwrap();
    store.begin_session(&sid("A"), T0).unwrap();
    let engine = Arc::new(Engine::default());
    *engine.reply.lock().unwrap() = "Garder le sondage pour la version 2".into();
    (store, book, engine)
}

const TALK: &str =
    "Passage fictif assez long pour remplir une tranche de verbatim sans rien décider.";

#[test]
fn tranches_successives_sans_doublon_ni_ancien_passage() {
    let (mut store, book, engine) = meeting("tranches");
    say(&mut store, 0, "Ancienne partie, on garde tout.");
    step(&mut store, &book, &engine, LiveStage::Start);
    // Trop peu de matière : rien ne part.
    say(&mut store, 1, "Ici on garde le sondage pour la version 2.");
    step(&mut store, &book, &engine, LiveStage::Step);
    assert!(engine.bodies.lock().unwrap().is_empty());
    // Deux minutes plus tard, la tranche part avec le passage récent.
    for n in 2..15 {
        say(&mut store, n, TALK);
    }
    step(&mut store, &book, &engine, LiveStage::Step);
    let proposals = store.load_proposals(&sid("A")).unwrap();
    assert_eq!(proposals.len(), 1);
    assert_eq!(
        proposals[0].evidence()[0].quote,
        "Ici on garde le sondage pour la version 2."
    );
    {
        let bodies = engine.bodies.lock().unwrap();
        assert_eq!(bodies.len(), 1);
        assert!(bodies[0].len() < 4000, "tranche bornée");
    }

    // La même décision redite plus loin n'est pas proposée deux fois.
    say(
        &mut store,
        20,
        "Donc on garde le sondage pour la version 2, c'est noté.",
    );
    let state = step(&mut store, &book, &engine, LiveStage::Last);
    assert!(!state.done);
    assert_eq!(store.load_proposals(&sid("A")).unwrap().len(), 1);
    assert!(
        store
            .job_message(&sid("A"))
            .unwrap()
            .unwrap()
            .contains("1 déjà proposées")
    );
    // Un chiffre qui change est une autre décision.
    *engine.reply.lock().unwrap() = "Garder le sondage pour la version 3".into();
    say(
        &mut store,
        21,
        "Finalement on garde le sondage pour la version 3.",
    );
    step(&mut store, &book, &engine, LiveStage::Last);
    assert_eq!(store.load_proposals(&sid("A")).unwrap().len(), 2);
    let state = step(&mut store, &book, &engine, LiveStage::Last);
    assert_eq!(
        state,
        LiveState {
            waiting: 2,
            done: true
        }
    );
    // La note n'a pas bougé et chaque passage n'a été lu qu'une fois, hors chevauchement.
    assert_eq!(book.notes().count(), 0);
    assert_eq!(engine.bodies.lock().unwrap().len(), 3);
}

#[test]
fn seance_ouverte_fermee_a_la_voie_distante() {
    let (mut store, book, engine) = meeting("distant");
    step(&mut store, &book, &engine, LiveStage::Start);
    say(&mut store, 1, "Ici on garde le secret.");
    let refused = store.live_step(
        &book,
        &sid("A"),
        LiveStage::Last,
        &profile("https://fictif.invalid/v1"),
        engine.clone(),
    );
    assert!(refused.is_err());
    // Même en contournant la cadence, un aperçu distant refuse une réunion en cours.
    let mut selection = carnet_core::synthesis::Selection::new(sid("A"), false);
    let source = carnet_core::SourceRef::Segment {
        segment: SegmentId::new("p0001").unwrap(),
        revision: RevisionNumber::FIRST,
    };
    selection.add("P1", source).unwrap();
    let preview = |to: &str| zveno::inference::Preview::prepare(&store, &selection, &profile(to));
    assert!(preview("https://fictif.invalid/v1").is_err());
    assert!(preview(LOCAL_DESTINATION).is_ok());
    assert!(engine.bodies.lock().unwrap().is_empty());
}

/// `CARNET_LLAMA`, `CARNET_LLAMA_MODELE` · délai et justesse avec le vrai modèle.
#[test]
#[ignore = "modèle local requis"]
fn reunion_fictive_avec_le_vrai_moteur() {
    use zveno::inference::{LocalConfig, LocalTransport};
    let engine = Arc::new(LocalTransport::new(LocalConfig::from_env().unwrap()));
    let (mut store, book, _) = meeting("reel");
    let lines = [
        "Bonjour à tous, on commence par le point sur l'export.",
        "L'export en PDF prend trop de temps à maintenir.",
        "On décide de garder uniquement l'export Markdown pour la version 2.",
        "D'accord, je retire le bouton PDF.",
        "Alice doit envoyer le bilan de charge à l'équipe avant vendredi.",
        "Oui, je l'envoie jeudi soir au plus tard.",
        "Sinon, la salle de réunion était très bruyante hier.",
        "Est-ce qu'on prévient les clients avant ou après la livraison ? Personne n'a la réponse.",
        "On en reparle la semaine prochaine.",
        "Pour rappel, on garde uniquement l'export Markdown pour la version 2.",
        "Marc prépare la démo pour lundi.",
        "Très bien, merci à tous.",
    ];
    let go = |store: &mut Store, stage| {
        let state = store
            .live_step(&book, &sid("A"), stage, &engine.profile(), engine.clone())
            .unwrap();
        let start = Instant::now();
        while store.running(&sid("A")) {
            store.poll_job(&book, &sid("A")).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        if start.elapsed() > Duration::from_millis(100) {
            println!(
                "tranche calculée en {:.1?} · {:?}",
                start.elapsed(),
                store.job_message(&sid("A")).unwrap()
            );
        }
        state
    };
    go(&mut store, LiveStage::Start);
    for (n, line) in lines.iter().enumerate() {
        say(&mut store, 2 * n as u64, line);
        go(&mut store, LiveStage::Step);
    }
    while !go(&mut store, LiveStage::Last).done {}
    for p in store.load_proposals(&sid("A")).unwrap() {
        println!(
            "{:?} · {} · « {} »",
            p.kind(),
            p.text(),
            p.evidence()[0].quote
        );
    }
}
