//! N01 · identité et révisions d'une note, en mémoire. Données fictives.

use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, NoteDate, NoteError, NoteId, Notebook,
    ProjectId, RevisionNumber, SessionId, Visibility,
};

fn id<T>(make: fn(String) -> Result<T, NoteError>, value: &str) -> T {
    make(value.to_owned()).unwrap()
}

fn content(title: &str, blocks: &[(&str, &str, Visibility)]) -> Content {
    Content {
        title: title.to_owned(),
        project: Some(id(ProjectId::new, "import-pdf")),
        blocks: blocks
            .iter()
            .map(|(block, text, visibility)| Block {
                id: id(BlockId::new, block),
                text: (*text).to_owned(),
                visibility: *visibility,
            })
            .collect(),
    }
}

fn date() -> NoteDate {
    // 17/12/2026 18:40 à Paris, UTC+1.
    NoteDate::new(1_797_529_200_000, 60, "Europe/Paris").unwrap()
}

fn create(command: &str, session: &str, note: &str, title: &str) -> Command {
    Command::Create {
        id: id(CommandId::new, command),
        session: id(SessionId::new, session),
        note: id(NoteId::new, note),
        date: date(),
        author: id(AuthorId::new, "moi"),
        content: content(title, &[("b1", "PDF — mémoire", Visibility::Shareable)]),
    }
}

fn edit(command: &str, session: &str, note: &str, parent: u64, text: &str) -> Command {
    Command::Edit {
        id: id(CommandId::new, command),
        session: id(SessionId::new, session),
        note: id(NoteId::new, note),
        parent: revision(parent),
        author: id(AuthorId::new, "moi"),
        content: content(
            "Point PDF",
            &[
                ("b1", text, Visibility::Shareable),
                ("b2", "Ressenti personnel", Visibility::Private),
            ],
        ),
    }
}

fn revision(number: u64) -> RevisionNumber {
    RevisionNumber::new(number).unwrap()
}

fn setup() -> (Notebook, NoteId, NoteId) {
    let mut book = Notebook::default();
    let a = book
        .apply(create("c-a", "seance-1", "note-a", "Point PDF"))
        .unwrap();
    let b = book
        .apply(create("c-b", "seance-1", "note-b", "Point PDF"))
        .unwrap();
    (book, a.note, b.note)
}

#[test]
fn deux_notes_de_titre_identique_restent_distinctes() {
    let (book, a, b) = setup();

    assert_ne!(a, b);
    assert_eq!(book.current(&a).unwrap().content().title, "Point PDF");
    assert_eq!(book.current(&b).unwrap().content().title, "Point PDF");
    let session = id(SessionId::new, "seance-1");
    assert_eq!(book.notes_in(&session).count(), 2);
    assert_eq!(book.date(&a).unwrap().zone(), "Europe/Paris");
    assert_eq!(book.date(&a).unwrap().offset_minutes(), 60);
}

#[test]
fn un_identifiant_de_note_deja_pris_est_refuse() {
    let (mut book, _, _) = setup();

    let err = book
        .apply(create("c-c", "seance-2", "note-a", "Autre"))
        .unwrap_err();

    assert_eq!(err, NoteError::DuplicateNote);
    assert_eq!(
        book.session(&id(NoteId::new, "note-a")).unwrap().as_str(),
        "seance-1"
    );
}

#[test]
fn rejouer_une_commande_ne_cree_pas_de_seconde_revision() {
    let (mut book, a, _) = setup();

    let first = book
        .apply(edit("e-1", "seance-1", "note-a", 1, "Seuil ouvert"))
        .unwrap();
    let again = book
        .apply(edit("e-1", "seance-1", "note-a", 1, "Seuil ouvert"))
        .unwrap();
    let create_again = book
        .apply(create("c-a", "seance-1", "note-a", "Point PDF"))
        .unwrap();

    assert!(!first.replayed);
    assert!(again.replayed);
    assert_eq!(again.revision, first.revision);
    assert!(create_again.replayed);
    assert_eq!(create_again.revision, RevisionNumber::FIRST);
    assert_eq!(book.current(&a).unwrap().number().get(), 2);
}

#[test]
fn un_identifiant_de_commande_reutilise_pour_un_autre_contenu_est_refuse() {
    let (mut book, a, _) = setup();
    book.apply(edit("e-1", "seance-1", "note-a", 1, "Seuil ouvert"))
        .unwrap();

    let err = book
        .apply(edit("e-1", "seance-1", "note-a", 1, "Seuil fermé"))
        .unwrap_err();

    assert_eq!(err, NoteError::CommandReused);
    assert_eq!(
        book.current(&a).unwrap().content().blocks[0].text,
        "Seuil ouvert"
    );
}

#[test]
fn modifier_une_note_ne_touche_pas_l_autre() {
    let (mut book, a, b) = setup();

    let applied = book
        .apply(edit("e-1", "seance-1", "note-a", 1, "Seuil ouvert"))
        .unwrap();

    let current = book.current(&a).unwrap();
    assert_eq!(applied.revision.get(), 2);
    assert_eq!(current.parent(), Some(RevisionNumber::FIRST));
    assert_eq!(current.author().as_str(), "moi");
    assert_eq!(current.command().as_str(), "e-1");
    assert_eq!(current.content().blocks[1].visibility, Visibility::Private);
    let other = book.current(&b).unwrap();
    assert_eq!(other.number(), RevisionNumber::FIRST);
    assert_eq!(other.content().blocks[0].text, "PDF — mémoire");
    assert_eq!(other.content().blocks.len(), 1);
}

#[test]
fn presenter_une_ancienne_revision_sans_la_rendre_courante() {
    let (mut book, a, _) = setup();
    book.apply(edit("e-1", "seance-1", "note-a", 1, "Seuil ouvert"))
        .unwrap();
    book.apply(edit("e-2", "seance-1", "note-a", 2, "Seuil à 500 Mo"))
        .unwrap();

    let old = book.revision(&a, RevisionNumber::FIRST).unwrap();

    assert_eq!(old.parent(), None);
    assert_eq!(old.content().blocks[0].text, "PDF — mémoire");
    assert_eq!(
        book.current(&a).unwrap().content().blocks[0].text,
        "Seuil à 500 Mo"
    );
    assert_eq!(book.current(&a).unwrap().parent().unwrap().get(), 2);
    assert_eq!(
        book.revision(&a, revision(4)).unwrap_err(),
        NoteError::UnknownRevision
    );
}

#[test]
fn la_mauvaise_seance_ne_modifie_jamais_la_note() {
    let (mut book, a, b) = setup();

    let err = book
        .apply(edit("e-x", "seance-2", "note-a", 1, "Intrus"))
        .unwrap_err();

    assert_eq!(err, NoteError::WrongSession);
    assert_eq!(book.current(&a).unwrap().number(), RevisionNumber::FIRST);
    assert_eq!(book.current(&b).unwrap().number(), RevisionNumber::FIRST);
    // La commande refusée n'est pas mémorisée : la bonne séance peut la reprendre.
    let retry = book
        .apply(edit("e-x", "seance-1", "note-a", 1, "Intrus"))
        .unwrap();
    assert!(!retry.replayed);
}

#[test]
fn une_version_perimee_est_refusee_sans_effet() {
    let (mut book, a, b) = setup();
    book.apply(edit("e-1", "seance-1", "note-a", 1, "Seuil ouvert"))
        .unwrap();

    let err = book
        .apply(edit("e-2", "seance-1", "note-a", 1, "Écrit sur l'ancienne"))
        .unwrap_err();

    assert_eq!(
        err,
        NoteError::StaleRevision {
            current: revision(2)
        }
    );
    assert_eq!(
        book.current(&a).unwrap().content().blocks[0].text,
        "Seuil ouvert"
    );
    assert_eq!(book.current(&b).unwrap().number(), RevisionNumber::FIRST);
}

#[test]
fn entrees_invalides_refusees() {
    let (mut book, a, _) = setup();

    assert_eq!(NoteId::new("  ").unwrap_err(), NoteError::EmptyIdentifier);
    assert_eq!(
        NoteDate::new(0, 19 * 60, "Etc/X").unwrap_err(),
        NoteError::InvalidDate
    );
    assert_eq!(NoteDate::new(0, 0, "").unwrap_err(), NoteError::InvalidDate);
    assert_eq!(RevisionNumber::new(0), None);
    assert_eq!(
        book.apply(edit("e-u", "seance-1", "inconnue", 1, "x"))
            .unwrap_err(),
        NoteError::UnknownNote
    );
    let doubled = Command::Edit {
        id: id(CommandId::new, "e-d"),
        session: id(SessionId::new, "seance-1"),
        note: a.clone(),
        parent: RevisionNumber::FIRST,
        author: id(AuthorId::new, "moi"),
        content: content(
            "t",
            &[
                ("b1", "x", Visibility::Shareable),
                ("b1", "y", Visibility::Shareable),
            ],
        ),
    };
    assert_eq!(
        book.apply(doubled).unwrap_err(),
        NoteError::DuplicateBlock(id(BlockId::new, "b1"))
    );
    assert_eq!(book.current(&a).unwrap().number(), RevisionNumber::FIRST);
}

#[test]
fn preparer_n_ecrit_rien_et_une_decision_perimee_est_refusee_a_la_confirmation() {
    use carnet_core::Change;
    let (mut book, a, _) = setup();

    let Change::New(first) = book
        .prepare(edit("e-1", "seance-1", "note-a", 1, "A"))
        .unwrap()
    else {
        panic!("révision attendue");
    };
    let Change::New(rival) = book
        .prepare(edit("e-2", "seance-1", "note-a", 1, "B"))
        .unwrap()
    else {
        panic!("révision attendue");
    };
    assert_eq!(first.revision(), revision(2));
    assert_eq!(first.parent(), Some(RevisionNumber::FIRST));
    assert_eq!(book.current(&a).unwrap().number(), RevisionNumber::FIRST);

    book.confirm(first).unwrap();
    assert_eq!(
        book.confirm(rival).unwrap_err(),
        NoteError::StaleRevision {
            current: revision(2)
        }
    );
    assert_eq!(book.current(&a).unwrap().content().blocks[0].text, "A");
}
