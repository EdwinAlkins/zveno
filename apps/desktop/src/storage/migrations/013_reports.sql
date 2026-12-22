-- Une seule rédaction locale en attente par note. Un résultat validé devient un
-- bloc privé de révision. Aucune copie du verbatim dans ces tables.
CREATE TABLE report_jobs (
    note TEXT PRIMARY KEY NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    session TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    generation TEXT NOT NULL UNIQUE,
    base INTEGER NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('running','ready','interrupted')),
    result TEXT,
    CHECK((result IS NOT NULL) = (state='ready'))
) STRICT;
CREATE TABLE report_sources (
    generation TEXT NOT NULL REFERENCES report_jobs(generation) ON DELETE CASCADE,
    segment TEXT NOT NULL,
    revision INTEGER NOT NULL,
    PRIMARY KEY (generation,segment)
) STRICT;

-- Une nouvelle version, un retrait ou une reprise rend la sélection caduque.
CREATE TRIGGER report_change AFTER INSERT ON segments
BEGIN
    DELETE FROM report_jobs WHERE session=NEW.session;
END;
CREATE TRIGGER report_remove BEFORE DELETE ON segments
BEGIN
    DELETE FROM report_jobs WHERE session=OLD.session;
END;
CREATE TRIGGER report_reopen AFTER UPDATE OF ended_utc_ms ON sessions
WHEN NEW.ended_utc_ms IS NULL
BEGIN
    DELETE FROM report_jobs WHERE session=NEW.id;
END;
