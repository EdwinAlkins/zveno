-- D01 · verbatim, propositions dérivées et marques de suppression.
CREATE TABLE segments (
    session TEXT NOT NULL REFERENCES sessions (id),
    id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    track TEXT NOT NULL CHECK (track IN ('micro', 'sortie')),
    start_ms INTEGER NOT NULL,
    stability TEXT NOT NULL CHECK (stability IN ('hypothese', 'final')),
    text TEXT NOT NULL,
    PRIMARY KEY (session, id, revision)
) STRICT;

CREATE TABLE proposals (
    session TEXT NOT NULL REFERENCES sessions (id),
    id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('decision', 'question_ouverte', 'action')),
    owner TEXT,
    due TEXT,
    text TEXT NOT NULL,
    review TEXT NOT NULL CHECK (review IN ('attente', 'acceptee', 'rejetee')),
    PRIMARY KEY (session, id)
) STRICT;

-- Extraits recopiés du verbatim ou des notes : dérivés à retirer avec leur source.
CREATE TABLE evidence (
    session TEXT NOT NULL,
    proposal TEXT NOT NULL,
    position INTEGER NOT NULL,
    note TEXT,
    block TEXT,
    segment TEXT,
    revision INTEGER NOT NULL,
    quote TEXT NOT NULL,
    PRIMARY KEY (session, proposal, position),
    FOREIGN KEY (session, proposal) REFERENCES proposals (session, id) ON DELETE CASCADE,
    CHECK ((segment IS NULL) <> (note IS NULL AND block IS NULL))
) STRICT;

-- Point de suppression : conservé après effacement pour refuser les résultats tardifs.
-- Ne contient que l'identifiant de séance, le mode et l'instant.
CREATE TABLE erasures (
    session TEXT NOT NULL,
    mode TEXT NOT NULL CHECK (mode IN ('verbatim', 'seance')),
    requested_utc_ms INTEGER NOT NULL,
    PRIMARY KEY (session, mode)
) STRICT;
