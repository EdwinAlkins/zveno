-- Préférences de l'utilisateur sur ce poste (accélération matérielle…). Jamais de secret ici.
CREATE TABLE preferences (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;
