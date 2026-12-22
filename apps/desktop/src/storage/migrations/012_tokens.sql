-- Réservation sans texte, adresse ni identifiant de séance. Le mois est celui du départ.
CREATE TABLE token_reservations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    month TEXT NOT NULL,
    estimate INTEGER NOT NULL CHECK(estimate > 0),
    uncertain INTEGER NOT NULL DEFAULT 0 CHECK(uncertain IN (0,1))
) STRICT;
CREATE INDEX token_month ON token_reservations(month);
