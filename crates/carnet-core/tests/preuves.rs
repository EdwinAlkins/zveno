//! R01 · propositions et preuves versionnées, rejouées sur le cas PDF fictif.

use carnet_core::{
    Decision, EvidenceError, Kind, NoteId, Proposal, ProposalId, Resolved, Resolver, Review,
    Segment, SegmentId, SessionId, Stability, Track, TranscriptError, citing,
};
use serde_json::Value;

mod common;

use common::{block, rev, segment, session, world};

/// Réponse simulée : les trois faits attendus du cas, avec leurs extraits.
fn proposals(input: &Value) -> Vec<Proposal> {
    let session = session(input);
    let make = |id: &str, kind, text: &str, evidence| {
        Proposal::new(
            ProposalId::new(id).unwrap(),
            session.clone(),
            kind,
            text,
            evidence,
        )
        .unwrap()
    };
    vec![
        make(
            "P1",
            Kind::Decision,
            "Conserver le sondage",
            vec![
                segment("S45", 1, "Finalement on garde le sondage."),
                block("N4", 1, "Sondage confirmé"),
            ],
        ),
        make(
            "P2",
            Kind::OpenQuestion,
            "Seuil à déterminer",
            vec![segment("S45", 1, "On ne fixe pas de seuil aujourd’hui.")],
        ),
        make(
            "P3",
            Kind::Action {
                owner: Some("moi".into()),
                due: None,
            },
            "Préparer un jeu d’un million de lignes",
            vec![segment(
                "S46",
                1,
                "Je prépare un jeu d’un million de lignes.",
            )],
        ),
    ]
}

#[test]
fn rejouer_pdf_resout_chaque_preuve_dans_la_bonne_seance() {
    let w = world();
    let resolver = Resolver::new(&w.notebook, [&w.pdf, &w.other]);
    let facts = w.input["attendus"]["faits"].as_array().unwrap();
    let items = proposals(&w.input);
    assert_eq!(items.len(), facts.len());

    for (proposal, fact) in items.iter().zip(facts) {
        let resolved = resolver.resolve_all(proposal).unwrap();
        assert_eq!(proposal.text(), fact["sens"].as_str().unwrap());
        let Resolved::Segment(first) = &resolved[0] else {
            panic!("la première preuve du cas est un segment");
        };
        assert_eq!(first.id.as_str(), fact["preuves"][0].as_str().unwrap());
        assert_eq!(first.stability, Stability::Final);
        assert_eq!(proposal.review(), Review::Pending);
    }
    // S45 existe aussi dans l'autre réunion : la séance de la proposition l'emporte.
    let Resolved::Segment(s45) = resolver.resolve_all(&items[0]).unwrap().remove(0) else {
        panic!()
    };
    assert!(s45.text.contains("sondage"));
    let Kind::Action { owner, due } = items[2].kind() else {
        panic!()
    };
    assert_eq!(
        owner.as_deref(),
        w.input["attendus"]["faits"][2]["responsable"].as_str()
    );
    assert_eq!(due, &None, "aucune échéance inventée");
}

#[test]
fn plusieurs_sources_par_affirmation_et_plusieurs_affirmations_par_extrait() {
    let w = world();
    let items = proposals(&w.input);
    let resolver = Resolver::new(&w.notebook, [&w.pdf]);

    let p1 = resolver.resolve_all(&items[0]).unwrap();
    assert_eq!(p1.len(), 2);
    assert!(matches!(&p1[1], Resolved::Block { revision, .. } if revision.number() == rev(1)));

    let s45 = segment("S45", 1, "").source;
    let ids: Vec<_> = citing(&items, &s45).map(|p| p.id().as_str()).collect();
    assert_eq!(ids, ["P1", "P2"]);
    let n4 = block("N4", 7, "").source;
    let ids: Vec<_> = citing(&items, &n4).map(|p| p.id().as_str()).collect();
    assert_eq!(
        ids,
        ["P1"],
        "repérage par bloc, quelle que soit la révision"
    );
}

#[test]
fn refus_hypothese_revision_inconnue_extrait_absent_et_autre_reunion() {
    let w = world();
    let resolver = Resolver::new(&w.notebook, [&w.pdf, &w.other]);
    let pdf = session(&w.input);

    for (evidence, expected) in [
        (segment("S47", 1, "seuil"), EvidenceError::NotStabilized),
        (segment("S45", 2, "sondage"), EvidenceError::UnknownRevision),
        (block("N4", 2, "Sondage"), EvidenceError::UnknownRevision),
        (
            segment("S45", 1, "programme entier"),
            EvidenceError::InvalidQuote,
        ),
        (segment("S45", 1, "  "), EvidenceError::InvalidQuote),
        (segment("S50", 1, "mars"), EvidenceError::WrongSession),
        (segment("S99", 1, "sondage"), EvidenceError::UnknownSource),
        (block("N3", 1, "mémoire"), EvidenceError::PrivateSource),
        (block("N9", 1, "mémoire"), EvidenceError::UnknownSource),
    ] {
        assert_eq!(
            resolver.resolve(&pdf, &evidence).err(),
            Some(expected),
            "{evidence:?}"
        );
    }

    // Une note d'une autre séance est refusée comme étrangère, même avec un extrait exact.
    let other = SessionId::new("autre-reunion").unwrap();
    assert_eq!(
        resolver.resolve(&other, &block("N4", 1, "Sondage")).err(),
        Some(EvidenceError::WrongSession)
    );

    // Une seule preuve fautive suffit à refuser la proposition, avec sa position.
    let mixed = Proposal::new(
        ProposalId::new("P9").unwrap(),
        pdf,
        Kind::Decision,
        "Seuil fixé",
        vec![segment("S45", 1, "sondage"), segment("S47", 1, "seuil")],
    )
    .unwrap();
    assert_eq!(
        resolver.resolve_all(&mixed).err(),
        Some((1, EvidenceError::NotStabilized))
    );
}

#[test]
fn une_ancienne_revision_reste_citable_apres_correction() {
    let mut w = world();
    w.pdf
        .record(Segment {
            id: SegmentId::new("S45").unwrap(),
            revision: rev(2),
            track: Track::Output,
            start_ms: 1_124_000,
            stability: Stability::Final,
            text: "Finalement on garde le sondage. Seuil à revoir.".into(),
        })
        .unwrap();
    assert_eq!(
        w.pdf
            .record(Segment {
                id: SegmentId::new("S45").unwrap(),
                revision: rev(4),
                track: Track::Output,
                start_ms: 0,
                stability: Stability::Final,
                text: String::new(),
            })
            .unwrap_err(),
        TranscriptError::UnexpectedRevision { expected: rev(3) }
    );
    let resolver = Resolver::new(&w.notebook, [&w.pdf]);
    let pdf = session(&w.input);

    assert!(
        resolver
            .resolve(&pdf, &segment("S45", 1, "aujourd’hui"))
            .is_ok()
    );
    assert!(
        resolver
            .resolve(&pdf, &segment("S45", 2, "Seuil à revoir"))
            .is_ok()
    );
    assert_eq!(
        resolver
            .resolve(&pdf, &segment("S45", 2, "aujourd’hui"))
            .err(),
        Some(EvidenceError::InvalidQuote)
    );
}

#[test]
fn revue_explicite_et_unique_sans_toucher_aux_notes() {
    let w = world();
    let mut items = proposals(&w.input);
    let n3 = NoteId::new("N3").unwrap();
    let before = w.notebook.current(&n3).unwrap().clone();

    items[0].decide(Decision::Accept).unwrap();
    items[1].decide(Decision::Reject).unwrap();
    assert_eq!(items[0].review(), Review::Accepted);
    assert_eq!(
        items[0].decide(Decision::Reject).err(),
        Some(EvidenceError::AlreadyReviewed(Review::Accepted))
    );
    assert_eq!(items[2].review(), Review::Pending);
    assert_eq!(w.notebook.current(&n3).unwrap(), &before);

    let pdf = session(&w.input);
    let empty = |text: &str, evidence| {
        Proposal::new(
            ProposalId::new("P0").unwrap(),
            pdf.clone(),
            Kind::Decision,
            text,
            evidence,
        )
        .err()
    };
    assert_eq!(empty("Seuil fixé", vec![]), Some(EvidenceError::NoEvidence));
    assert_eq!(
        empty(" ", vec![segment("S45", 1, "sondage")]),
        Some(EvidenceError::EmptyText)
    );
}

#[test]
fn s45_corrige_pendant_la_generation_invalide_deux_faits_et_preserve_s46() {
    use carnet_core::Inspection;
    let mut w = world();
    let pending = proposals(&w.input);
    let id = SegmentId::new("S45").unwrap();
    let mut s = w.pdf.current(&id).unwrap().clone();
    s.revision = rev(2);
    s.text = "Le sondage reste une option, décision reportée.".into();
    w.pdf.record(s).unwrap();
    let resolver = Resolver::new(&w.notebook, [&w.other, &w.pdf]);
    let views: Vec<_> = pending.into_iter().map(|p| resolver.inspect(p)).collect();
    for view in &views[..2] {
        assert!(view.current().is_none());
        let Inspection::Visible { proofs, .. } = view else {
            panic!()
        };
        assert_eq!(proofs[0].start_ms, Some(1_124_000));
        assert_eq!(
            proofs[0].changed,
            Some((
                rev(2),
                "Le sondage reste une option, décision reportée.".into()
            ))
        );
    }
    assert_eq!(views[2].current().unwrap().id().as_str(), "P3");
    let missing = Resolver::new(&w.notebook, [&w.other]).inspect(proposals(&w.input).remove(0));
    assert_eq!(
        missing,
        Inspection::Unavailable(ProposalId::new("P1").unwrap())
    );
    assert!(!format!("{missing:?}").contains("sondage"));
}

#[test]
fn decouper_fusionner_ou_rendre_prive_un_bloc_n_attribue_pas_sa_preuve_a_un_voisin() {
    use carnet_core::{AuthorId, BlockId, Command, CommandId, Inspection, Visibility};
    for scenario in ["voisin", "coupe", "fusion", "prive"] {
        let mut w = world();
        let pending = proposals(&w.input).remove(0);
        let note = NoteId::new("N4").unwrap();
        let mut content = w.notebook.current(&note).unwrap().content().clone();
        let mut other = content.blocks[0].clone();
        other.id = BlockId::new("b2").unwrap();
        match scenario {
            "voisin" => content.blocks.push(other),
            "coupe" => {
                other.text = content.blocks[0].text.split_off(9);
                content.blocks.push(other);
            }
            "fusion" => {
                other.text.push_str(" Nouvelle information.");
                content.blocks = vec![other];
            }
            _ => content.blocks[0].visibility = Visibility::Private,
        }
        w.notebook
            .apply(Command::Edit {
                id: CommandId::new("e1").unwrap(),
                session: session(&w.input),
                note: note.clone(),
                parent: rev(1),
                author: AuthorId::new("moi").unwrap(),
                content: content.clone(),
            })
            .unwrap();
        let view = Resolver::new(&w.notebook, [&w.pdf]).inspect(pending);
        assert_eq!(view.current().is_some(), scenario == "voisin");
        assert_eq!(
            matches!(view, Inspection::Unavailable(_)),
            matches!(scenario, "prive" | "fusion")
        );
        assert_eq!(w.notebook.current(&note).unwrap().content(), &content);
    }
}

#[test]
fn trois_plans_independants_sans_divulguer_les_titres_prives() {
    use carnet_core::{Block, BlockId, Visibility, templates::Template};
    let w = world();
    let resolver = Resolver::new(&w.notebook, [&w.pdf]);
    let facts = proposals(&w.input);
    let views: Vec<_> = facts.iter().cloned().map(|p| resolver.inspect(p)).collect();
    let notes = vec![
        Block {
            id: BlockId::new("prive").unwrap(),
            text: "# Ne pas publier".into(),
            visibility: Visibility::Private,
        },
        Block {
            id: BlockId::new("public").unwrap(),
            text: "## Sondage\n# Prochain point".into(),
            visibility: Visibility::Shareable,
        },
    ];
    let original = notes.clone();
    let plans = Template::ALL.map(|t| t.propose(&notes, &views, &[]));
    assert_eq!(plans[0].sections.len(), 6);
    assert_eq!(plans[0].sections[2].items, [0]);
    assert!(plans[0].sections[3].items.is_empty());
    assert_eq!(plans[1].private_count, 1);
    assert_eq!(plans[1].sections[0].items, [0, 2]);
    assert_eq!(plans[1].sections[1].items, [1]);
    assert_eq!(plans[2].sections[0].title, "Sondage");
    assert_eq!(plans[2].sections[0].items, [0]);
    assert!(!format!("{plans:?}").contains("Ne pas publier"));
    for template in Template::ALL {
        let no_data = template.propose(&[], &[], &[]);
        assert!(no_data.sections.iter().all(|s| s.items.is_empty()));
        let no_voice = Proposal::new(
            ProposalId::new("note").unwrap(),
            session(&w.input),
            Kind::Decision,
            "Accord écrit",
            vec![block("N4", 1, "Sondage confirmé")],
        )
        .unwrap();
        let written = template.propose(&notes, &[resolver.inspect(no_voice)], &[]);
        assert_eq!(written.sections.iter().flat_map(|s| &s.items).count(), 1);
        let cancelled = template.propose(&[], &views, &[facts[0].evidence()[0].source.clone()]);
        assert_eq!(cancelled.withdrawn, 2);
        assert_eq!(
            cancelled
                .sections
                .iter()
                .flat_map(|s| s.items.iter().copied())
                .collect::<Vec<_>>(),
            [2]
        );
    }
    assert_eq!(notes, original);
    assert_eq!(plans[0].sections[2].items, [0]);
    assert!(
        views
            .iter()
            .all(|i| i.current().unwrap().review() == Review::Pending)
    );
}

#[test]
fn risques_et_motivations_sont_explicitement_cites() {
    use carnet_core::templates::Template;
    let mut w = world();
    let mut items = vec![];
    for (id, text) in [
        ("S70", "Risque de saturation"),
        ("S71", "Motivation du choix, éviter une copie"),
    ] {
        w.pdf
            .record(Segment {
                id: SegmentId::new(id).unwrap(),
                revision: rev(1),
                track: Track::Output,
                start_ms: 0,
                stability: Stability::Final,
                text: text.into(),
            })
            .unwrap();
        let fact = Proposal::new(
            ProposalId::new(id).unwrap(),
            session(&w.input),
            Kind::OpenQuestion,
            text,
            vec![segment(id, 1, text)],
        )
        .unwrap();
        items.push(Resolver::new(&w.notebook, [&w.pdf]).inspect(fact));
    }
    let plan = Template::Technical.propose(&[], &items, &[]);
    assert_eq!(plan.sections[3].items, [0]);
    assert_eq!(plan.sections[1].items, [1]);
    assert_eq!(plan.sections[2].items.len(), 0);
}

#[test]
fn mail_de_suivi_avec_les_seuls_ajouts_acceptes() {
    let w = world();
    let mut items = proposals(&w.input);
    items[0].decide(Decision::Accept).unwrap();
    items[1].decide(Decision::Reject).unwrap();
    items[2].decide(Decision::Accept).unwrap();
    let n3 = NoteId::new("N3").unwrap();
    let revision = w.notebook.current(&n3).unwrap();
    let date = w.notebook.date(&n3).unwrap();
    let mail = carnet_core::export::follow_up(revision, date, &items);
    assert!(mail.starts_with("Objet : Suivi · "));
    assert!(mail.contains("\nDécisions\n- Conserver le sondage\n"));
    assert!(mail.contains("\nActions\n- Préparer un jeu d’un million de lignes (moi)\n"));
    // Proposition refusée, blocs de la note et références techniques absents.
    assert!(!mail.contains("Seuil à déterminer"));
    assert!(!mail.contains("S45"));
    for block in &revision.content().blocks {
        if !block.text.trim().is_empty() {
            assert!(!mail.contains(block.text.trim()));
        }
    }
    let none = carnet_core::export::follow_up(revision, date, &[]);
    assert!(none.contains("Aucune décision ni action n'a été retenue."));
}
