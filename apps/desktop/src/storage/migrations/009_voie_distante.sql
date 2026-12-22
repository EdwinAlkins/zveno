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
