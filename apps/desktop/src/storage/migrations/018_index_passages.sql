-- Entrée de recherche de chaque passage, comme 017 pour les notes. Sans elle, corriger un
-- passage parcourt tout l'index pour y retrouver la version à remplacer.
CREATE TABLE search_segments (
    session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    segment TEXT NOT NULL,
    entry INTEGER NOT NULL,
    PRIMARY KEY (session, segment)
) STRICT, WITHOUT ROWID;
INSERT OR IGNORE INTO search_segments
SELECT session,ref,rowid FROM search
WHERE kind='segment' AND session IN (SELECT id FROM sessions);
