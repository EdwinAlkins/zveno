-- N01 · notes, révisions et blocs. Une ligne de révision par commande appliquée.
CREATE TABLE sessions (
    id TEXT PRIMARY KEY NOT NULL,
    started_utc_ms INTEGER NOT NULL,
    ended_utc_ms INTEGER
) STRICT;

CREATE TABLE notes (
    id TEXT PRIMARY KEY NOT NULL,
    session TEXT NOT NULL REFERENCES sessions (id),
    created_utc_ms INTEGER NOT NULL,
    offset_minutes INTEGER NOT NULL CHECK (offset_minutes BETWEEN -1080 AND 1080),
    zone TEXT NOT NULL
) STRICT;

CREATE TABLE revisions (
    note TEXT NOT NULL REFERENCES notes (id),
    number INTEGER NOT NULL CHECK (number > 0),
    parent INTEGER,
    author TEXT NOT NULL,
    command TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    project TEXT,
    PRIMARY KEY (note, number),
    CHECK ((number = 1 AND parent IS NULL) OR parent = number - 1)
) STRICT;

CREATE TABLE blocks (
    note TEXT NOT NULL,
    revision INTEGER NOT NULL,
    position INTEGER NOT NULL,
    id TEXT NOT NULL,
    text TEXT NOT NULL,
    visibility TEXT NOT NULL CHECK (visibility IN ('private', 'shareable')),
    PRIMARY KEY (note, revision, position),
    UNIQUE (note, revision, id),
    FOREIGN KEY (note, revision) REFERENCES revisions (note, number)
) STRICT;
