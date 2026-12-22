//! D03 · export Markdown sans écrasement ni succès trompeur.

mod common;

use std::os::unix::fs::PermissionsExt;

use carnet_core::export::{Choice, document};
use carnet_core::{
    AuthorId, Block, BlockId, Command, CommandId, Content, NoteDate, NoteId, Notebook, ProjectId,
    SessionId, Visibility,
};
use zveno::export::{ExportError, write, write_with};

fn manual_note(title: &str, private: bool) -> (Notebook, NoteId) {
    let mut book = Notebook::default();
    let note = NoteId::new("n1").unwrap();
    book.apply(Command::Create {
        id: CommandId::new("c1").unwrap(),
        session: SessionId::new("manuel-n1").unwrap(),
        note: note.clone(),
        // 17/12/2026 23:30 à Paris = 22:30 UTC.
        date: NoteDate::new(1_797_546_600_000, 60, "Europe/Paris").unwrap(),
        author: AuthorId::new("moi").unwrap(),
        content: Content {
            title: title.into(),
            project: Some(ProjectId::new("pdf").unwrap()),
            blocks: vec![
                Block {
                    id: BlockId::new("corps").unwrap(),
                    text: "Texte humain".into(),
                    visibility: if private {
                        Visibility::Private
                    } else {
                        Visibility::Shareable
                    },
                },
                Block {
                    id: BlockId::new("perso").unwrap(),
                    text: "Mémo personnel".into(),
                    visibility: Visibility::Private,
                },
            ],
        },
    })
    .unwrap();
    (book, note)
}

#[test]
fn note_manuelle_privee_par_defaut_puis_choix_explicite() {
    let (book, note) = manual_note("Réunion", true);
    let rev = book.current(&note).unwrap();
    let date = book.date(&note).unwrap();
    let default = document(rev, date, &[], Choice::default());
    assert_eq!(
        default,
        "# Réunion\n\n*2026-12-17 23:30 (Europe/Paris) · projet pdf · révision 1*\n"
    );
    let all = document(
        rev,
        date,
        &[],
        Choice {
            include_private: true,
            follow_up: false,
        },
    );
    assert!(all.contains("Texte humain") && all.contains("Mémo personnel"));
}

#[test]
fn titre_chemin_doublon_et_aucun_ecrasement() {
    let dir = common::scratch("d03", "doublon");
    std::fs::create_dir_all(&dir).unwrap();
    let (book, note) = manual_note("../../Point PDF/secret", false);
    let rev = book.current(&note).unwrap();
    let text = document(rev, book.date(&note).unwrap(), &[], Choice::default());
    assert!(text.contains("Texte humain") && !text.contains("Mémo personnel"));

    let title = &rev.content().title;
    let first = write(&dir, title, &text).unwrap();
    assert_eq!(first.path, dir.join("Point PDF-secret.md"));
    assert!(!first.renamed);
    let second = write(&dir, title, "autre").unwrap();
    assert_eq!(second.path, dir.join("Point PDF-secret (2).md"));
    assert!(second.renamed);
    assert_eq!(std::fs::read_to_string(&first.path).unwrap(), text);
    let mode = std::fs::metadata(&first.path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
    // Rien hors du dossier, aucun fichier temporaire restant.
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
}

#[test]
fn destination_en_lecture_seule_ou_absente() {
    let dir = common::scratch("d03", "lecture-seule");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let err = write(&dir, "Note", "texte").unwrap_err();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(err, ExportError::Write(_)), "{err:?}");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let missing = dir.join("absent");
    assert!(matches!(
        write(&missing, "Note", "x"),
        Err(ExportError::NotADirectory(_))
    ));
}

#[test]
fn ecriture_interrompue_sans_fichier_final_ni_succes() {
    let dir = common::scratch("d03", "interruption");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Note.md"), "existant").unwrap();
    let err = write_with(&dir, "Note", |file| {
        use std::io::Write;
        file.write_all(b"# Note\n\nmoit")?;
        Err(std::io::Error::other("disque plein simulé"))
    })
    .unwrap_err();
    assert!(err.to_string().contains("aucun fichier créé"), "{err}");
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names, ["Note.md"]);
    assert_eq!(
        std::fs::read_to_string(dir.join("Note.md")).unwrap(),
        "existant"
    );
}
