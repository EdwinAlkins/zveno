//! P06 · parcours de bout en bout sur le cas PDF fictif, dans un répertoire temporaire.
//!
//! Saisie et sauvegarde réelles (SQLite, thread d'écriture), verbatim rejoué depuis le cas,
//! proposition par un transport simulé, preuves, export Markdown. Le transport est ensuite
//! coupé pendant une nouvelle génération, la note est modifiée, puis le transport rétabli.
//! Aucun appel réseau, aucun périphérique.

use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use carnet_core::synthesis::{Selection, validate};
use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, Decision, EditSeq, NoteDate, NoteId,
    Resolver, RevisionNumber, Segment, SegmentId, SessionId, SourceRef, Stability, Track, export,
};
use serde_json::Value;
use zveno::inference::{
    GenerationError, LOCAL_DESTINATION, LocalConfig, LocalTransport, Preview, SimulatedTransport,
    Simulation, SynthesisRequest,
};
use zveno::storage::{Ack, Acks, Request, Saver, Store};

const CASE: &str = include_str!("../../../docs/cas/pdf.json");

/// Réponse fixe du double, au format décodé par `inference::parse_response`.
const RESPONSE: &str = r#"{"propositions": [
  {"type": "decision", "texte": "Conserver le sondage",
   "preuves": [{"source": "S45", "revision": 1, "extrait": "Finalement on garde le sondage."}]},
  {"type": "question_ouverte", "texte": "Seuil à déterminer",
   "preuves": [{"source": "S45", "revision": 1, "extrait": "On ne fixe pas de seuil aujourd’hui."}]},
  {"type": "action", "texte": "Préparer un jeu d’un million de lignes",
   "preuves": [{"source": "S46", "revision": 1, "extrait": "Je prépare un jeu d’un million de lignes."}],
   "responsable": "moi"}
]}"#;

const NOTE: &str = "note-pdf";
const SHARED_BLOCK: &str = "b2";
const OFFLINE_EDIT: &str = "Ajout écrit pendant la coupure : relancer l'équipe sur le seuil.";

pub struct Outcome {
    pub private_text: String,
    pub request: SynthesisRequest,
    pub accepted: usize,
    pub flagged: usize,
    pub refused: usize,
    pub offline_error: GenerationError,
    pub offline_revision: u64,
    pub attempts: usize,
    pub received: usize,
    pub first_export: PathBuf,
    pub second_export: PathBuf,
}

fn content(input: &Value, shared: &str) -> Content {
    let n3 = &input["notes"][0];
    Content {
        title: "Point PDF".into(),
        project: None,
        blocks: vec![
            Block {
                id: BlockId::new(n3["id"].as_str().unwrap()).unwrap(),
                text: n3["texte"].as_str().unwrap().into(),
                visibility: carnet_core::Visibility::Private,
            },
            Block {
                id: BlockId::new(SHARED_BLOCK).unwrap(),
                text: shared.into(),
                visibility: carnet_core::Visibility::Shareable,
            },
        ],
    }
}

fn ack(acks: &Acks) -> Ack {
    acks.recv_timeout(Duration::from_secs(10)).expect("accusé")
}

/// Écrit un fichier neuf en 0600. Refuse d'écraser.
fn write_new(path: &Path, text: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(text.as_bytes())
}

pub fn run(dir: &Path, log: &mut dyn Write) -> Outcome {
    scenario(dir, log, None, false, None).unwrap()
}

fn scenario(
    dir: &Path,
    log: &mut dyn Write,
    mut reader: Option<&mut dyn BufRead>,
    review: bool,
    local: Option<LocalConfig>,
) -> Option<Outcome> {
    let input: Value = serde_json::from_str(CASE).unwrap();
    let session = SessionId::new(input["session"].as_str().unwrap()).unwrap();
    let note = NoteId::new(NOTE).unwrap();
    let date = NoteDate::new(1_797_529_200_000, 60, "Europe/Paris").unwrap();
    let end = date.utc_ms() + 1_200_000;

    // 1. Base privée et verbatim rejoué depuis le cas (segments finaux).
    let (mut store, book) = Store::open(dir).unwrap();
    store.begin_session(&session, date.utc_ms()).unwrap();
    for s in input["segments"].as_array().unwrap() {
        store
            .record_segment(
                &session,
                &Segment {
                    id: SegmentId::new(s["id"].as_str().unwrap()).unwrap(),
                    revision: RevisionNumber::new(s["revision"].as_u64().unwrap()).unwrap(),
                    track: if s["piste"] == "micro" {
                        Track::Microphone
                    } else {
                        Track::Output
                    },
                    start_ms: s["debut_s"].as_u64().unwrap() * 1000,
                    stability: Stability::Final,
                    text: s["texte"].as_str().unwrap().into(),
                },
            )
            .unwrap();
    }
    writeln!(
        log,
        "1. Verbatim rejoué : 3 segments finaux (S41, S45, S46)"
    )
    .unwrap();

    // 2. Saisie : note avec un bloc privé (N3) et un bloc partageable, via le thread d'écriture.
    let (saver, acks) = Saver::spawn(store, book, || {});
    saver
        .send(Request::Apply(Command::Create {
            id: CommandId::new("c-pdf").unwrap(),
            session: session.clone(),
            note: note.clone(),
            date,
            author: AuthorId::new("moi").unwrap(),
            content: content(&input, "Décisions à relire après la réunion."),
        }))
        .unwrap();
    let Ack::Command { result, .. } = ack(&acks) else {
        panic!()
    };
    result.unwrap();
    let (mut store, book) = saver.close();
    writeln!(log, "2. Note saisie et sauvegardée (révision 1, N3 privée)").unwrap();

    // 3. Sélection après arrêt, texte exact à envoyer, génération par le double en ligne.
    store.end_session(&session, end).unwrap();
    let transcript = store.load_transcript(&session).unwrap();
    let resolver = Resolver::new(&book, [&transcript]);
    let personal = input["micro_personnel_confirme"].as_bool().unwrap();
    let mut selection = Selection::new(session.clone(), personal);
    for id in ["S41", "S45", "S46"] {
        selection
            .add(
                id,
                SourceRef::Segment {
                    segment: SegmentId::new(id).unwrap(),
                    revision: RevisionNumber::FIRST,
                },
            )
            .unwrap();
    }
    selection
        .add(
            "B2",
            SourceRef::Block {
                note: note.clone(),
                block: BlockId::new(SHARED_BLOCK).unwrap(),
                revision: RevisionNumber::FIRST,
            },
        )
        .unwrap();
    let profile = match &local {
        // Voie locale : rien ne quitte le poste, aucun coût.
        Some(config) => Simulation {
            destination: LOCAL_DESTINATION.into(),
            model: config
                .model
                .file_name()
                .map_or("local".into(), |n| n.to_string_lossy().into_owned()),
            max_input_bytes: 16 * 1024,
            micro_euros_per_kb: 0,
        },
        None => Simulation {
            destination: "https://simulation.invalid".into(),
            model: "pdf-fictif".into(),
            // Petite limite en mode interactif pour essayer le découpage sur le cas PDF.
            max_input_bytes: if reader.is_some() { 150 } else { 4096 },
            micro_euros_per_kb: 1000,
        },
    };
    if let Some(reader) = reader.as_mut() {
        writeln!(
            log,
            "B2 · note partageable   S41 · hypothèse   S45 · décision   S46 · action"
        )
        .unwrap();
        writeln!(
            log,
            "Saisissez les codes séparés par des espaces. Entrée seule annule."
        )
        .unwrap();
        log.flush().unwrap();
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let mut chosen = Selection::new(session.clone(), personal);
        for label in line.split_whitespace() {
            let Some((_, source)) = selection.entries().find(|(id, _)| *id == label) else {
                writeln!(log, "Source indisponible. Simulation annulée.").unwrap();
                return None;
            };
            if chosen.add(label, source.clone()).is_err() {
                writeln!(log, "Source répétée. Simulation annulée.").unwrap();
                return None;
            }
        }
        chosen.entries().next()?;
        selection = chosen;
    }
    let preview = Preview::prepare(&store, &selection, &profile).unwrap();
    // Affichage limité à cet exemple avec données fictives.
    writeln!(
        log,
        "   Simulation locale · {} · {} · estimation fictive {} µ€ en entrée",
        preview.profile().destination,
        preview.profile().model,
        preview.estimated_micro_euros()
    )
    .unwrap();
    for (i, body) in preview.parts().iter().enumerate() {
        writeln!(
            log,
            "   Lot {}/{} · {} octets\n{body}",
            i + 1,
            preview.parts().len(),
            body.len()
        )
        .unwrap();
    }
    if preview.parts().len() > 1 {
        writeln!(log, "Limite de {} octets dépassée. Relancez avec un seul des lots proposés. Aucun appel effectué.", profile.max_input_bytes).unwrap();
        return None;
    }
    assert_eq!(
        preview.parts()[0],
        selection.request_body(&resolver).unwrap()
    );
    let transport = SimulatedTransport::new(RESPONSE);
    if let Some(reader) = reader {
        writeln!(log, "Tapez oui pour confirmer cette simulation unique, sans réseau ni frais. Toute autre réponse annule.").unwrap();
        log.flush().unwrap();
        let mut answer = String::new();
        reader.read_line(&mut answer).unwrap();
        if answer.trim() == "oui" {
            preview
                .confirm(&store, &selection, &profile, &transport)
                .unwrap();
        } else {
            preview.refuse();
        }
        writeln!(log, "Appels au simulateur local · {}", transport.attempts()).unwrap();
        return None;
    }
    if review {
        let wait = if let Some(config) = local {
            writeln!(log, "Synthèse locale en cours, sans réseau…").unwrap();
            store
                .start_job(
                    preview,
                    &selection,
                    &profile,
                    std::sync::Arc::new(LocalTransport::new(config)),
                )
                .unwrap();
            Duration::from_secs(900)
        } else {
            store
                .start_job(
                    preview,
                    &selection,
                    &profile,
                    std::sync::Arc::new(transport),
                )
                .unwrap();
            Duration::from_secs(5)
        };
        let deadline = std::time::Instant::now() + wait;
        while store.running(&session) {
            assert!(std::time::Instant::now() < deadline, "simulateur bloqué");
            store.poll_job(&book, &session).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        let proposals = store.load_proposals(&session).unwrap();
        writeln!(
            log,
            "{} propositions en attente. Ouvrir le menu de la note puis « Relire les ajouts ».",
            proposals.len()
        )
        .unwrap();
        writeln!(
            log,
            "cargo run --offline --locked -p zveno -- --dossier '{}'",
            dir.display()
        )
        .unwrap();
        return None;
    }
    // Choix de confirmation simulé dans le parcours automatisé.
    let items = preview
        .confirm(&store, &selection, &profile, &transport)
        .unwrap();
    let request = transport.requests().pop().unwrap();
    // Seul le bloc de note est signalé comme tel, pour le moteur local.
    let notes: Vec<_> = request
        .sources
        .iter()
        .filter(|s| matches!(s.reference, SourceRef::Block { .. }))
        .map(|s| s.label.as_str())
        .collect();
    assert_eq!(notes, ["B2"]);
    let report = validate(&selection, &resolver, "gen1", items).unwrap();
    let flagged = report.valid.iter().filter(|v| !v.flags.is_empty()).count();
    let mut proposals: Vec<_> = report.valid.into_iter().map(|v| v.proposal).collect();
    for proposal in &mut proposals {
        // Relecture simulée : acceptation explicite, une par une.
        proposal.decide(Decision::Accept).unwrap();
        store.save_proposal(proposal).unwrap();
        let source = resolver.resolve_all(proposal).unwrap();
        writeln!(
            log,
            "   {} ← {}",
            proposal.text(),
            source
                .iter()
                .map(|r| r.text())
                .collect::<Vec<_>>()
                .join(" | ")
        )
        .unwrap();
    }
    writeln!(
        log,
        "3. Génération simulée : {} propositions acceptées, {} signalées, {} refusées",
        proposals.len(),
        flagged,
        report.refused.len()
    )
    .unwrap();

    // 4. Premier export.
    let first_export = dir.join("export-1.md");
    write_new(
        &first_export,
        &export::markdown(book.current(&note).unwrap(), &proposals),
    )
    .unwrap();
    writeln!(log, "4. Export : {}", first_export.display()).unwrap();

    // 5. Coupure pendant une nouvelle génération, puis modification de la note.
    transport.set_online(false);
    let offline_error = Preview::prepare(&store, &selection, &profile)
        .unwrap()
        .confirm(&store, &selection, &profile, &transport)
        .unwrap_err();
    writeln!(
        log,
        "5. Réseau coupé : nouvelle génération en échec ({offline_error:?})"
    )
    .unwrap();
    let (saver, acks) = Saver::spawn(store, book, || {});
    let mut draft = carnet_core::Draft::restored(
        "Décisions à relire après la réunion.",
        RevisionNumber::FIRST,
    );
    let seq: EditSeq = draft.edit(format!("{}\n{OFFLINE_EDIT}", draft.text()));
    saver
        .send(Request::SaveDraft {
            note: note.clone(),
            seq,
            author: AuthorId::new("moi").unwrap(),
            content: content(&input, draft.text()),
        })
        .unwrap();
    let Ack::Draft { seq, result, .. } = ack(&acks) else {
        panic!()
    };
    let offline_revision = result.clone().unwrap().get();
    draft.acknowledge(seq, result);
    writeln!(
        log,
        "   Note modifiée hors ligne : révision {offline_revision} sauvegardée"
    )
    .unwrap();

    // 6. Retour du réseau : aucune relance.
    transport.set_online(true);
    std::thread::sleep(Duration::from_millis(200));
    let (store, book) = saver.close();
    drop(store);
    let attempts = transport.attempts();
    let received = transport.received().len();
    writeln!(
        log,
        "6. Réseau rétabli : {attempts} tentatives au total, {received} corps reçus par le double"
    )
    .unwrap();

    // 7. Second export, depuis la base rouverte.
    let (store, reopened) = Store::open(dir).unwrap();
    let stored = store.load_proposals(&session).unwrap();
    let second_export = dir.join("export-2.md");
    write_new(
        &second_export,
        &export::markdown(reopened.current(&note).unwrap(), &stored),
    )
    .unwrap();
    writeln!(log, "7. Export après coupure : {}", second_export.display()).unwrap();
    drop(book);

    Some(Outcome {
        private_text: input["notes"][0]["texte"].as_str().unwrap().into(),
        request,
        accepted: proposals.len(),
        flagged,
        refused: report.refused.len(),
        offline_error,
        offline_revision,
        attempts,
        received,
        first_export,
        second_export,
    })
}

fn main() {
    // Deux lancements en conteneur peuvent partager le même numéro de processus.
    let launch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("zveno-p06-{}-{launch}", std::process::id()));
    println!(
        "Parcours P06 · données fictives · répertoire {}",
        dir.display()
    );
    if std::env::args().nth(1).as_deref() == Some("--relecture") {
        scenario(&dir, &mut std::io::stdout(), None, true, None);
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--relecture-locale") {
        let Some(config) = LocalConfig::from_env() else {
            println!("Définir CARNET_LLAMA et CARNET_LLAMA_MODELE (chemins absolus).");
            return;
        };
        scenario(&dir, &mut std::io::stdout(), None, true, Some(config));
        if let Ok(Some(message)) = Store::open(&dir).map(|(store, _)| {
            store
                .job_message(&SessionId::new("demo-pdf").unwrap())
                .ok()
                .flatten()
        }) {
            println!("{message}");
        }
        return;
    }
    if std::env::args().nth(1).as_deref() == Some("--apercu") {
        scenario(
            &dir,
            &mut std::io::stdout(),
            Some(&mut std::io::stdin().lock()),
            false,
            None,
        );
        println!("Dossier temporaire du cas fictif · {}", dir.display());
        return;
    }
    let outcome = run(&dir, &mut std::io::stdout());
    let exported = std::fs::read_to_string(&outcome.second_export).unwrap();
    println!("\n--- {} ---\n{exported}", outcome.second_export.display());
    println!(
        "Supprimer le répertoire après lecture : rm -r {}",
        dir.display()
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use zveno::inference::TransportError;

    #[test]
    fn choix_interactif_sur_pdf() {
        for (i, (answers, expected)) in [
            ("B2 S45\noui\n", "Appels au simulateur local · 1"),
            ("S45\nnon\n", "Appels au simulateur local · 0"),
            ("S45\n", "Appels au simulateur local · 0"),
            ("N3 S45\noui\n", "Source indisponible"),
            ("B2 S41 S45 S46\noui\n", "Aucun appel effectué"),
        ]
        .into_iter()
        .enumerate()
        {
            let dir = std::env::temp_dir().join(format!("zveno-s01-{}-{i}", std::process::id()));
            let mut log = Vec::new();
            scenario(&dir, &mut log, Some(&mut answers.as_bytes()), false, None);
            let display = String::from_utf8(log).unwrap();
            assert!(display.contains(expected), "{display}");
            assert!(!display.contains("PDF — mémoire"));
            if i == 0 {
                assert!(display.contains("[B2 v1]") && display.contains("[S45 v1]"));
                assert!(!display.contains("[S41 v1]") && !display.contains("[S46 v1]"));
            }
            if i == 4 {
                assert!(display.contains("Lot 2/"));
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn parcours_complet_coupure_sans_renvoi_et_sans_n3() {
        let dir = std::env::temp_dir().join(format!("zveno-p06-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut log = Vec::new();
        let outcome = run(&dir, &mut log);

        // Rien de privé ne part, et le double n'a reçu que la première génération.
        assert!(!outcome.request.body.contains(&outcome.private_text));
        assert!(outcome.request.body.contains("[S45 v1]"));
        assert!(outcome.request.body.contains("[B2 v1] Décisions à relire"));
        assert_eq!(
            (outcome.accepted, outcome.flagged, outcome.refused),
            (3, 0, 0)
        );
        assert_eq!(
            outcome.offline_error,
            GenerationError::Transport(TransportError::Offline)
        );
        assert_eq!(
            outcome.attempts, 2,
            "une tentative en ligne, une hors ligne"
        );
        assert_eq!(outcome.received, 1, "aucun renvoi au retour du réseau");

        // La note reste modifiable hors ligne, et l'export suit sans N3.
        assert_eq!(outcome.offline_revision, 2);
        let first = std::fs::read_to_string(&outcome.first_export).unwrap();
        let second = std::fs::read_to_string(&outcome.second_export).unwrap();
        for text in [&first, &second] {
            assert!(!text.contains("PDF — mémoire"), "N3 exportée");
            assert!(text.contains("**Décision** — Conserver le sondage (S45 v1)"));
            assert!(
                text.contains("**Action · moi** — Préparer un jeu d’un million de lignes (S46 v1)")
            );
        }
        assert!(!first.contains(OFFLINE_EDIT));
        assert!(second.contains(OFFLINE_EDIT));
        // Pas d'écrasement d'un export existant.
        assert!(write_new(&outcome.first_export, "x").is_err());
        let log = String::from_utf8(log).unwrap();
        assert!(log.contains("6. Réseau rétabli : 2 tentatives au total, 1 corps reçus"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn f06_trois_generations_avec_saisie_et_preuves_modifiees() {
    use carnet_core::{Inspection, Proposal, ProposalId, Review};
    use zveno::storage::{ChangePassage, Erasure, ReviewChoice};
    let dir = std::env::temp_dir().join(format!(
        "f06-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    scenario(&dir, &mut Vec::new(), None, true, None);
    let note = NoteId::new(NOTE).unwrap();
    let (mut store, book) = Store::open(&dir).unwrap();
    let session = book.session(&note).unwrap().clone();
    let original = book.current(&note).unwrap().content().clone();
    let gen1 = store.load_proposals(&session).unwrap();
    assert_eq!(gen1.len(), 3);
    let generation = |n| {
        gen1.iter()
            .map(|p| {
                Proposal::new(
                    ProposalId::new(format!("g{n}-{}", p.id().as_str())).unwrap(),
                    session.clone(),
                    p.kind().clone(),
                    p.text(),
                    p.evidence().to_vec(),
                )
                .unwrap()
            })
            .collect::<Vec<_>>()
    };
    let choose = |p: &Proposal, base, parent: Option<u64>, decision, replacement: Option<&str>| {
        ReviewChoice {
            template: Default::default(),
            note: note.clone(),
            base: RevisionNumber::new(base).unwrap(),
            parent: parent.and_then(RevisionNumber::new),
            proposal: p.id().clone(),
            decision,
            replacement: replacement.map(str::to_string),
        }
    };
    let first = choose(&gen1[0], 1, None, Decision::Accept, Some("Plan maintenu"));
    store.decide(&book, &first).unwrap();
    assert!(store.decide(&book, &first).is_err());
    let gen2 = generation(2);
    let stale = choose(&gen1[1], 1, Some(1), Decision::Accept, None);
    let (saver, acks) = Saver::spawn(store, book, || {});
    let mut modified = original.clone();
    modified.blocks[1].text = "Ajout manuel pendant le calcul.".into();
    saver
        .send(Request::Apply(Command::Edit {
            note: note.clone(),
            session: session.clone(),
            id: CommandId::new("e-2").unwrap(),
            parent: RevisionNumber::FIRST,
            author: AuthorId::new("moi").unwrap(),
            content: modified.clone(),
        }))
        .unwrap();
    assert!(matches!(ack(&acks), Ack::Command { result: Ok(_), .. }));
    let (mut store, book) = saver.close();
    for p in &gen2 {
        store.save_proposal(p).unwrap();
    }
    assert!(store.decide(&book, &stale).is_err());
    store
        .decide(&book, &choose(&gen2[1], 2, Some(1), Decision::Reject, None))
        .unwrap();
    let gen3 = generation(3);
    for p in gen2.iter().chain(&gen3) {
        store.save_proposal(p).unwrap();
    }
    store
        .decide(&book, &choose(&gen3[2], 2, Some(2), Decision::Accept, None))
        .unwrap();
    drop(store);
    let (mut store, book) = Store::open(&dir).unwrap();
    let page = store.review_page(&book, &note).unwrap();
    assert_eq!(page.items.len(), 9);
    assert_eq!(page.history.len(), 3);
    assert_eq!(page.history[2].parent.unwrap().get(), 2);
    assert_eq!(page.originals.len(), 2);
    assert!(page.items.iter().all(|i| i.current().is_some()));
    assert_eq!(page.accepted().len(), 2);
    assert!(page.accepted().iter().any(|p| p.text() == "Plan maintenu"));
    assert!(
        page.items
            .iter()
            .any(|i| i.current().unwrap().review() == Review::Rejected)
    );
    assert_eq!(
        book.revision(&note, RevisionNumber::FIRST)
            .unwrap()
            .content(),
        &original
    );
    assert_eq!(book.current(&note).unwrap().content(), &modified);
    let mut change = ChangePassage {
        session: session.clone(),
        id: SegmentId::new("S45").unwrap(),
        expected: RevisionNumber::FIRST,
        text: Some("À rediscuter.".into()),
    };
    store.change_passage(&change).unwrap();
    let page = store.review_page(&book, &note).unwrap();
    assert_eq!(
        page.items.iter().filter(|p| p.current().is_none()).count(),
        6
    );
    assert_eq!(page.accepted().len(), 1);
    assert!(page.accepted()[0].text().contains("million"));
    assert!(
        store
            .decide(&book, &choose(&gen3[0], 2, Some(3), Decision::Accept, None))
            .is_err()
    );
    change.expected = RevisionNumber::new(2).unwrap();
    change.text = None;
    store.change_passage(&change).unwrap();
    let page = store.review_page(&book, &note).unwrap();
    assert_eq!(page.items.len(), 3);
    assert!(page.history[0].replacement.is_none());
    assert!(
        page.items
            .iter()
            .all(|p| matches!(p, Inspection::Visible { .. }))
    );
    store.erase(&session, Erasure::Session, 0).unwrap();
    store.integrity_check().unwrap();
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
