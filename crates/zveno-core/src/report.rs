//! Identité du bloc de compte rendu et protection des corrections manuelles.
use zveno_i18n::lang::{Lang, with};
use zveno_i18n::tr;

/// Mention écrite dans un nouveau compte rendu, selon la langue choisie. Visible, sans rôle
/// dans l’autorisation du remplacement.
pub fn footer() -> &'static str {
    tr!("report-footer")
}

fn heading() -> &'static str {
    tr!("report-heading")
}

/// Un compte rendu reste reconnu après un changement de langue.
fn is_heading(line: &str) -> bool {
    let title = line.trim().strip_prefix("## ");
    title.is_some_and(|t| Lang::ALL.into_iter().any(|l| with(l, || t == heading())))
}

fn has_footer(text: &str) -> bool {
    Lang::ALL
        .into_iter()
        .any(|l| with(l, || text.contains(footer())))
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
            // Aussi un titre complété à la main, dans toute langue de l'application.
            Lang::ALL
                .into_iter()
                .any(|l| with(l, || b.text.contains(&format!("## {}", heading()))))
                || has_footer(&b.text)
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
        // Titre complété et mention effacée : seul le début du titre protège encore.
        let human = "## Compte rendu du lundi\n\nCorrection manuelle  \n".to_owned();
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
        for lang in Lang::ALL {
            let refused = with(lang, || make(book.current(&note).unwrap(), 1, false));
            assert!(refused.is_none(), "{lang:?}");
        }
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
