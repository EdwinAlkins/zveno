-- Métadonnées uniquement. Les bornes UTF-8 désignent le bloc produit, jamais
-- un texte déduit d'un marqueur Markdown. Une suppression retire les liens.
CREATE TABLE report_links (
    pending TEXT REFERENCES report_jobs(generation) ON DELETE CASCADE,
    published TEXT REFERENCES revisions(command) ON DELETE CASCADE,
    first_byte INTEGER NOT NULL CHECK(first_byte >= 0),
    last_byte INTEGER NOT NULL CHECK(last_byte > first_byte),
    session TEXT NOT NULL,
    segment TEXT NOT NULL,
    revision INTEGER NOT NULL,
    CHECK((pending IS NULL) <> (published IS NULL)),
    FOREIGN KEY(session,segment,revision) REFERENCES segments(session,id,revision) ON DELETE CASCADE
) STRICT;
CREATE INDEX report_links_pending ON report_links(pending);
CREATE INDEX report_links_published ON report_links(published,first_byte);
CREATE INDEX report_links_source ON report_links(session,segment,revision);
