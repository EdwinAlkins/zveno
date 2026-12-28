-- Schéma complet d'une base neuve.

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

-- D01 · verbatim, propositions dérivées et marques de suppression.
CREATE TABLE segments (
    session TEXT NOT NULL REFERENCES sessions (id),
    id TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision > 0),
    track TEXT NOT NULL CHECK (track IN ('micro', 'sortie')),
    start_ms INTEGER NOT NULL,
    stability TEXT NOT NULL CHECK (stability IN ('hypothese', 'final')),
    text TEXT NOT NULL,
    -- NULL : fin non mesurée.
    end_ms INTEGER CHECK (end_ms IS NULL OR end_ms > start_ms),
    corrected INTEGER NOT NULL DEFAULT 0 CHECK (corrected IN (0, 1)),
    PRIMARY KEY (session, id, revision)
) STRICT;

-- Même si la sauvegarde restaurée précède la séance, un ancien résultat doit rester refusé.
CREATE TABLE removed_segments (
    session TEXT NOT NULL,
    id TEXT NOT NULL,
    PRIMARY KEY (session, id)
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

-- C14 · Entrée de recherche de chaque note, puis de chaque passage. Sans elles, chaque
-- sauvegarde parcourt tout l'index pour y retrouver la version à remplacer.
CREATE TABLE search_notes (
    note TEXT PRIMARY KEY NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
    entry INTEGER NOT NULL
) STRICT;

CREATE TABLE search_segments (
    session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    segment TEXT NOT NULL,
    entry INTEGER NOT NULL,
    PRIMARY KEY (session, segment)
) STRICT, WITHOUT ROWID;

-- Une version relue référence le texte humain. Les ajouts restent des dérivés effaçables.
CREATE TABLE readings (
    note TEXT NOT NULL,
    number INTEGER NOT NULL CHECK (number > 0),
    parent INTEGER,
    base INTEGER NOT NULL,
    -- NULL : sans gabarit.
    template TEXT,
    PRIMARY KEY (note, number),
    FOREIGN KEY (note, base) REFERENCES revisions (note, number) ON DELETE CASCADE,
    FOREIGN KEY (note, parent) REFERENCES readings (note, number),
    CHECK ((number = 1 AND parent IS NULL) OR parent = number - 1)
) STRICT;

CREATE TABLE choices (
    session TEXT NOT NULL,
    proposal TEXT NOT NULL,
    note TEXT NOT NULL,
    number INTEGER NOT NULL,
    replacement TEXT,
    PRIMARY KEY (session, proposal),
    UNIQUE (note, number),
    FOREIGN KEY (session, proposal) REFERENCES proposals (session, id) ON DELETE CASCADE,
    FOREIGN KEY (note, number) REFERENCES readings (note, number) ON DELETE CASCADE
) STRICT;

-- Dernière tentative seulement. Le message est construit localement, sans contenu reçu.
CREATE TABLE synthesis_jobs (
    session TEXT PRIMARY KEY NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    token TEXT UNIQUE NOT NULL,
    message TEXT NOT NULL
) STRICT;

-- S05 · Voie distante réglée par l'utilisateur (ADR 005). Une seule ligne de réglages. La clé
-- n'est jamais ici : elle reste au trousseau du système.
CREATE TABLE remote_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    base_url TEXT NOT NULL,
    model TEXT NOT NULL,
    monthly_tokens INTEGER NOT NULL CHECK (monthly_tokens >= 0),
    -- Heure UTC en millisecondes de la case « Je suis conscient… », NULL si décochée.
    consent_utc_ms INTEGER
) STRICT;

-- Tokens annoncés par le fournisseur, par mois UTC (« AAAA-MM »).
CREATE TABLE token_usage (
    month TEXT PRIMARY KEY NOT NULL,
    tokens INTEGER NOT NULL CHECK (tokens >= 0)
) STRICT;

-- Réservation sans texte, adresse ni identifiant de séance. Le mois est celui du départ.
CREATE TABLE token_reservations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    month TEXT NOT NULL,
    estimate INTEGER NOT NULL CHECK (estimate > 0),
    uncertain INTEGER NOT NULL DEFAULT 0 CHECK (uncertain IN (0, 1))
) STRICT;
CREATE INDEX token_month ON token_reservations (month);

-- Préférences de l'utilisateur sur ce poste (accélération matérielle…). Jamais de secret ici.
CREATE TABLE preferences (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;

-- B06 · Réunion de l'agenda reliée à une note. Le titre et l'heure de début gardés ici
-- permettent de retrouver la réunion après un nouvel import, même si son identifiant change.
CREATE TABLE note_meetings (
    note TEXT PRIMARY KEY NOT NULL,
    uid TEXT NOT NULL,
    start_utc_ms INTEGER NOT NULL,
    title TEXT NOT NULL
) STRICT;

-- Une seule rédaction locale en attente par note. Un résultat validé devient un
-- bloc privé de révision. Aucune copie du verbatim dans ces tables.
CREATE TABLE report_jobs (
    note TEXT PRIMARY KEY NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
    session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    generation TEXT NOT NULL UNIQUE,
    base INTEGER NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('running', 'ready', 'interrupted')),
    result TEXT,
    CHECK ((result IS NOT NULL) = (state = 'ready'))
) STRICT;

CREATE TABLE report_sources (
    generation TEXT NOT NULL REFERENCES report_jobs (generation) ON DELETE CASCADE,
    segment TEXT NOT NULL,
    revision INTEGER NOT NULL,
    PRIMARY KEY (generation, segment)
) STRICT;

-- Une nouvelle version, un retrait ou une reprise rend la sélection caduque.
CREATE TRIGGER report_change AFTER INSERT ON segments
BEGIN
    DELETE FROM report_jobs WHERE session = NEW.session;
END;
CREATE TRIGGER report_remove BEFORE DELETE ON segments
BEGIN
    DELETE FROM report_jobs WHERE session = OLD.session;
END;
CREATE TRIGGER report_reopen AFTER UPDATE OF ended_utc_ms ON sessions
WHEN NEW.ended_utc_ms IS NULL
BEGIN
    DELETE FROM report_jobs WHERE session = NEW.id;
END;

-- Métadonnées uniquement. Les bornes UTF-8 désignent le bloc produit, jamais
-- un texte déduit d'un marqueur Markdown. Une suppression retire les liens.
CREATE TABLE report_links (
    pending TEXT REFERENCES report_jobs (generation) ON DELETE CASCADE,
    published TEXT REFERENCES revisions (command) ON DELETE CASCADE,
    first_byte INTEGER NOT NULL CHECK (first_byte >= 0),
    last_byte INTEGER NOT NULL CHECK (last_byte > first_byte),
    session TEXT NOT NULL,
    segment TEXT NOT NULL,
    revision INTEGER NOT NULL,
    CHECK ((pending IS NULL) <> (published IS NULL)),
    FOREIGN KEY (session, segment, revision)
        REFERENCES segments (session, id, revision) ON DELETE CASCADE
) STRICT;
CREATE INDEX report_links_pending ON report_links (pending);
CREATE INDEX report_links_published ON report_links (published, first_byte);
CREATE INDEX report_links_source ON report_links (session, segment, revision);

-- L'absence de fin seule ne distingue pas une note manuelle d'une capture.
-- Un témoin sans contenu est posé avant l'ouverture des entrées.
CREATE TABLE capture_marks (
    session TEXT PRIMARY KEY NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    interrupted INTEGER NOT NULL CHECK (interrupted IN (0, 1))
) STRICT;

-- C13 · Une absence de texte n'est pas un silence. Métadonnées seules, jamais de contenu.
-- Position zéro de la séance, gardée d'un enregistrement à l'autre.
CREATE TABLE capture_clock (
    session TEXT PRIMARY KEY NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    origin_utc_ms INTEGER NOT NULL
) STRICT;

-- Piste vide : les deux. Fin absente : toujours en cours quand la capture s'est arrêtée.
CREATE TABLE capture_events (
    session TEXT NOT NULL REFERENCES sessions (id) ON DELETE CASCADE,
    start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
    kind TEXT NOT NULL CHECK (kind IN
        ('pause', 'arret', 'coupure', 'inattendu', 'piste', 'absence', 'perte', 'transcription')),
    track TEXT NOT NULL CHECK (track IN ('', 'micro', 'sortie')),
    end_ms INTEGER CHECK (end_ms IS NULL OR end_ms >= start_ms),
    cause TEXT NOT NULL,
    PRIMARY KEY (session, start_ms, kind, track)
) STRICT;
