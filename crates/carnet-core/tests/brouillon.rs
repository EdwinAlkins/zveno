//! N02 · accusés de sauvegarde et texte affiché. Ordre des messages imposé, sans délai.

use carnet_core::{Draft, RevisionNumber, SaveStatus};

fn rev(n: u64) -> RevisionNumber {
    RevisionNumber::new(n).unwrap()
}

#[test]
fn un_accuse_ancien_ne_remplace_ni_le_texte_ni_l_etat_modifie() {
    let mut draft = Draft::default();
    for i in 1..=6 {
        draft.edit(format!("v{i}"));
    }
    let seven = draft.edit("v7");
    assert_eq!(draft.pending().unwrap().0, seven);
    let eight = draft.edit("v8");

    draft.acknowledge(seven, Ok(rev(3)));

    assert_eq!(draft.text(), "v8");
    assert_eq!(draft.status(), SaveStatus::Modified);
    assert_eq!(draft.pending(), Some((eight, "v8")));

    // Second accusé de 7 : aucune régression.
    draft.acknowledge(seven, Ok(rev(3)));
    draft.acknowledge(eight, Ok(rev(4)));
    draft.acknowledge(seven, Ok(rev(3)));
    assert_eq!(draft.status(), SaveStatus::Saved(rev(4)));
    assert_eq!(draft.pending(), None);
    assert_eq!(draft.text(), "v8");
}

#[test]
fn un_echec_reste_visible_jusqu_a_une_ecriture_plus_recente_reussie() {
    let mut draft = Draft::restored("base", rev(1));
    assert_eq!(draft.status(), SaveStatus::Saved(rev(1)));
    let one = draft.edit("a");

    draft.acknowledge(one, Err("disque plein".into()));
    assert_eq!(draft.status(), SaveStatus::Failed("disque plein".into()));
    assert_eq!(draft.pending(), Some((one, "a")));

    let two = draft.edit("ab");
    assert_eq!(draft.status(), SaveStatus::Failed("disque plein".into()));
    draft.acknowledge(two, Ok(rev(2)));
    assert_eq!(draft.status(), SaveStatus::Saved(rev(2)));

    // Un échec tardif d'une écriture déjà dépassée ne revient pas.
    draft.acknowledge(one, Err("disque plein".into()));
    assert_eq!(draft.status(), SaveStatus::Saved(rev(2)));
}

#[test]
fn un_accuse_pour_un_numero_jamais_emis_est_ignore() {
    let mut draft = Draft::default();
    let one = draft.edit("a");
    let fake = {
        let mut other = Draft::default();
        other.edit("x");
        other.edit("y")
    };
    assert!(fake > one);

    draft.acknowledge(fake, Ok(rev(1)));

    assert_eq!(draft.status(), SaveStatus::Modified);
}
