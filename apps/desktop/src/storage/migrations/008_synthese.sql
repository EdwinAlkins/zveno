-- Dernière tentative seulement. Le message est construit localement, sans contenu reçu.
CREATE TABLE synthesis_jobs (
    session TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    token TEXT UNIQUE NOT NULL,
    message TEXT NOT NULL
) STRICT;
