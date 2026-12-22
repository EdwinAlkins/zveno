ALTER TABLE segments ADD COLUMN corrected INTEGER NOT NULL DEFAULT 0 CHECK(corrected IN (0,1));
-- Même si la sauvegarde restaurée précède la séance, un ancien résultat doit rester refusé.
CREATE TABLE removed_segments (
    session TEXT NOT NULL,
    id TEXT NOT NULL,
    PRIMARY KEY (session, id)
) STRICT;
