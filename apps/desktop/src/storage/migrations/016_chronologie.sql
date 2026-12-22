-- C13 · Une absence de texte n'est pas un silence. Métadonnées seules, jamais de contenu.
-- Position zéro de la séance, gardée d'un enregistrement à l'autre.
CREATE TABLE capture_clock (
    session TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    origin_utc_ms INTEGER NOT NULL
) STRICT;
-- Piste vide : les deux. Fin absente : toujours en cours quand la capture s'est arrêtée.
CREATE TABLE capture_events (
    session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    start_ms INTEGER NOT NULL CHECK(start_ms >= 0),
    kind TEXT NOT NULL CHECK(kind IN
        ('pause','arret','coupure','inattendu','piste','absence','perte','transcription')),
    track TEXT NOT NULL CHECK(track IN ('','micro','sortie')),
    end_ms INTEGER CHECK(end_ms IS NULL OR end_ms >= start_ms),
    cause TEXT NOT NULL,
    PRIMARY KEY(session,start_ms,kind,track)
) STRICT;
