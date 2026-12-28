//! Identité du bloc de compte rendu et protection des corrections manuelles.
/// Mention visible, sans rôle dans l’autorisation du remplacement.
pub const FOOTER: &str = "_Rédigé sur cet ordinateur à partir du verbatim. À relire._";
const FOOTER_EN: &str = "_Written on this computer from the transcript. Please review._";
const HEADING: &str = "## Compte rendu";
const HEADING_EN: &str = "## Meeting summary";

/// Mention écrite dans un nouveau compte rendu, selon la langue choisie.
pub fn footer() -> &'static str {
    crate::t!(FOOTER, FOOTER_EN)
}

fn heading() -> &'static str {
    crate::t!(HEADING, HEADING_EN)
}

/// Un compte rendu reste reconnu après un changement de langue.
fn is_heading(line: &str) -> bool {
    matches!(line.trim(), HEADING | HEADING_EN)
}

fn has_footer(text: &str) -> bool {
    text.contains(FOOTER) || text.contains(FOOTER_EN)
}

use crate::{
    AuthorId, Block, BlockId, Command, CommandId, NoteId, Revision, SessionId, Visibility,
};

pub const AUTHOR: &str = "zveno/rapport";

/// Seule la révision écrite par le moteur possède encore son bloc privé d'origine.
/// Les titres et pieds de page d'une note ancienne incitent à comparer, sans autoriser
/// un remplacement. Une saisie humaine produit une nouvelle révision.
pub fn generated(revision: &Revision) -> bool {
    revision.author().as_str() == AUTHOR
        && revision.content().blocks.last().is_some_and(|block| {
            block.visibility == Visibility::Private
                && block.id.as_str() == revision.command().as_str()
                && block.id.as_str().starts_with("rapport-")
        })
}
pub fn ambiguous(revision: &Revision) -> bool {
    !generated(revision)
        && revision.content().blocks.iter().any(|b| {
            b.text.contains(HEADING) || b.text.lines().any(is_heading) || has_footer(&b.text)
        })
}

/// Texte de la note sans les comptes rendus qu'il contient. Mention finale effacée : tout ce
/// qui suit le titre est écarté, le moteur ne doit pas se relire.
pub fn without_report(text: &str) -> String {
    let mut inside = false;
    let mut out = String::new();
    for line in text.lines() {
        inside |= is_heading(line);
        if !inside {
            out.push_str(line);
            out.push('\n');
        }
        inside &= !has_footer(line);
    }
    out
}

/// Comptes rendus seuls, du titre à la mention finale. Sans cette mention, rien n'est retenu
/// après le titre suivant de même niveau : le reste appartient à la personne.
pub fn only_report(text: &str) -> String {
    let mut inside = false;
    let mut out = String::new();
    for line in text.lines() {
        if is_heading(line) {
            inside = true;
        } else if line.starts_with("# ") || line.starts_with("## ") {
            inside = false;
        }
        if inside {
            out.push_str(line);
            out.push('\n');
        }
        inside &= !has_footer(line);
    }
    out
}

pub fn edit(
    session: SessionId,
    note: NoteId,
    revision: &Revision,
    id: &str,
    text: String,
    append: bool,
) -> Option<Command> {
    let mut content = revision.content().clone();
    if !append {
        if ambiguous(revision) {
            return None;
        }
        if generated(revision) {
            content.blocks.pop();
        }
    }
    if content.blocks.len() == 1 && content.blocks[0].text.is_empty() {
        content.blocks.clear();
    }
    content.blocks.push(Block {
        id: BlockId::new(id).ok()?,
        text,
        visibility: Visibility::Private,
    });
    Some(Command::Edit {
        id: CommandId::new(id).ok()?,
        session,
        note,
        parent: revision.number(),
        author: AuthorId::new(AUTHOR).ok()?,
        content,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn titre_et_pied_copies_ne_donnent_aucun_droit() {
        use crate::{NoteDate, Notebook};
        let note = NoteId::new("note").unwrap();
        let session = SessionId::new("s").unwrap();
        let mut book = Notebook::default();
        let human = format!("## Compte rendu\n\nCorrection manuelle  \n{FOOTER}\n");
        book.apply(Command::Create {
            session: session.clone(),
            note: note.clone(),
            author: AuthorId::new("moi").unwrap(),
            id: CommandId::new("c").unwrap(),
            date: NoteDate::new(0, 0, "UTC").unwrap(),
            content: crate::Content {
                title: "Titre".into(),
                project: None,
                blocks: vec![Block {
                    id: BlockId::new("b").unwrap(),
                    text: human.clone(),
                    visibility: Visibility::Private,
                }],
            },
        })
        .unwrap();
        let make = |rev: &Revision, i, append| {
            edit(
                session.clone(),
                note.clone(),
                rev,
                &format!("rapport-{i}"),
                format!("Version {i}"),
                append,
            )
        };
        assert!(make(book.current(&note).unwrap(), 1, false).is_none());
        for i in 1..=3 {
            book.apply(make(book.current(&note).unwrap(), i, i == 1).unwrap())
                .unwrap();
            let rev = book.current(&note).unwrap();
            assert_eq!(rev.content().blocks.len(), 2);
            assert_eq!(rev.content().blocks[0].text, human);
            assert_eq!(rev.content().blocks[1].text, format!("Version {i}"));
            let out = crate::export::document(
                rev,
                book.date(&note).unwrap(),
                &[],
                crate::export::Choice {
                    include_private: true,
                    follow_up: false,
                },
            );
            assert!(out.contains(&human));
        }
    }
}

mod claims;
pub use claims::{Citation, Claim, Document, Link, Nature, compare_sources, compose, timestamp};
