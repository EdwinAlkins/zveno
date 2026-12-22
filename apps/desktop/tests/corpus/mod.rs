//! D02 · jeu local reproductible, sans données de réunion.

use std::path::Path;

use carnet_core::{
    AuthorId, Change, Command, CommandId, NoteDate, NoteId, Notebook, ProjectId, SegmentId,
};
use zveno::storage::Store;

use crate::common::{DAY, T0, content, segment, sid};

pub fn write(store: &mut Store, book: &mut Notebook, command: Command) {
    let Change::New(pending) = book.prepare(command).unwrap() else {
        panic!("commande déjà appliquée");
    };
    store.write(&pending).unwrap();
    book.confirm(pending).unwrap();
}

pub fn populate(dir: &Path) -> (Store, Notebook) {
    let (mut store, mut book) = Store::open(dir).unwrap();
    for i in 0..1_000 {
        let session = format!("reunion-{i}");
        let project = ["Atlas", "Boréal", "Cobalt", "Delta"][i % 4];
        let day = (i * 60 / 1_000) as i64;
        let topic = [
            "Échéance",
            "Déploiement",
            "Qualité",
            "Budget",
            "Rétrospective",
        ][i % 5];
        let mut note = content(&format!(
            "Compte-rendu du rendez-vous de l’équipe {project}.\n\
             Vérifier la référence REF-{} dans le programme avant la mise à jour.\n\
             Ticket TASK-{} lié au sujet #{}.\n{}",
            10000 + i,
            2000 + i,
            5000 + i,
            "- Contrôler le plan PDF et prévenir l’équipe dès l’après-midi.\n".repeat(1 + i % 12)
        ));
        note.title = format!("{topic} · dossier {i}");
        note.project = Some(ProjectId::new(project).unwrap());
        write(
            &mut store,
            &mut book,
            Command::Create {
                id: CommandId::new(format!("creation-{i}")).unwrap(),
                session: sid(&session),
                note: NoteId::new(format!("note-{session}")).unwrap(),
                date: NoteDate::new(T0 + day * DAY, 60, "Europe/Paris").unwrap(),
                author: AuthorId::new("moi").unwrap(),
                content: note,
            },
        );
        if i % 10 == 0 {
            for n in 1..=3 {
                let mut part = segment(&session);
                part.id = SegmentId::new(format!("S{n}")).unwrap();
                part.start_ms = n * 5_000;
                part.text = format!("Verbatim témoin-{i}-{n} pour la prochaine livraison.");
                store.record_segment(&sid(&session), &part).unwrap();
            }
        }
    }
    (store, book)
}
