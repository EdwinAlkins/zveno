-- D02 · index plein texte des notes (révision courante) et des segments présents.
-- Le tokeniseur par défaut coupe sur les tirets et les soulignés. Les références comme
-- « PDF-123 » ou « REF_48213 » sont retrouvées par une requête de phrase, et les mots
-- composés par chacune de leurs parties. Les accents sont ignorés à la recherche.
CREATE VIRTUAL TABLE search USING fts5(
    title,
    body,
    kind UNINDEXED,
    ref UNINDEXED,
    session UNINDEXED,
    project UNINDEXED,
    utc_ms UNINDEXED,
    revision UNINDEXED,
    tokenize = 'unicode61 remove_diacritics 2'
);

INSERT INTO search (title, body, kind, ref, session, project, utc_ms, revision)
SELECT r.title,
       COALESCE((SELECT group_concat(b.text, char(10) ORDER BY b.position)
                 FROM blocks b WHERE b.note = n.id AND b.revision = r.number), ''),
       'note', n.id, n.session, COALESCE(r.project, ''), n.created_utc_ms, r.number
FROM notes n
JOIN revisions r ON r.note = n.id
WHERE r.number = (SELECT max(number) FROM revisions WHERE note = n.id);

INSERT INTO search (title, body, kind, ref, session, project, utc_ms, revision)
SELECT '', s.text, 'segment', s.id, s.session, '', se.started_utc_ms + s.start_ms, s.revision
FROM segments s
JOIN sessions se ON se.id = s.session
WHERE s.revision = (SELECT max(revision) FROM segments
                    WHERE session = s.session AND id = s.id);
