-- C14 · Entrée de recherche de chaque note. Sans elle, chaque sauvegarde automatique parcourt
-- tout l'index pour y retrouver la version à remplacer.
CREATE TABLE search_notes (
    note TEXT PRIMARY KEY NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    entry INTEGER NOT NULL
) STRICT;
INSERT OR IGNORE INTO search_notes
SELECT ref,rowid FROM search WHERE kind='note' AND ref IN (SELECT id FROM notes);
