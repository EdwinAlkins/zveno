use carnet_core::Note;

#[test]
fn saisir_une_note_vide_puis_relire_le_texte() {
    let mut note = Note::default();
    assert_eq!(note.text(), "");

    note.replace_text("PDF — mémoire");

    assert_eq!(note.text(), "PDF — mémoire");
}

#[test]
fn modifier_puis_effacer_sans_normaliser_le_markdown() {
    let mut note = Note::default();
    note.replace_text("Brouillon");
    let saisie = "  - PDF — mémoire  \n  - Seuil à vérifier\n";

    note.replace_text(saisie);
    assert_eq!(note.text(), saisie);

    note.replace_text("");
    assert_eq!(note.text(), "");
}
