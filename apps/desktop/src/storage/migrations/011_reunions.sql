-- B06 · Réunion de l'agenda reliée à une note. Le titre et l'heure de début gardés ici
-- permettent de retrouver la réunion après un nouvel import, même si son identifiant change.
CREATE TABLE note_meetings (
    note TEXT PRIMARY KEY NOT NULL,
    uid TEXT NOT NULL,
    start_utc_ms INTEGER NOT NULL,
    title TEXT NOT NULL
) STRICT;
