-- L'absence de fin seule ne distingue pas une note manuelle d'une capture.
-- Un témoin sans contenu est posé avant l'ouverture des entrées.
CREATE TABLE capture_marks (
    session TEXT PRIMARY KEY NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    interrupted INTEGER NOT NULL CHECK(interrupted IN (0,1))
) STRICT;
INSERT INTO capture_marks
SELECT id,1 FROM sessions s WHERE ended_utc_ms IS NULL
  AND EXISTS (SELECT 1 FROM segments WHERE session=s.id);
