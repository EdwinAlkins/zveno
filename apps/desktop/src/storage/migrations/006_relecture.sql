-- Une version relue référence le texte humain. Les ajouts restent des dérivés effaçables.
CREATE TABLE readings (
    note TEXT NOT NULL,
    number INTEGER NOT NULL CHECK (number > 0),
    parent INTEGER,
    base INTEGER NOT NULL,
    PRIMARY KEY (note,number),
    FOREIGN KEY (note,base) REFERENCES revisions(note,number) ON DELETE CASCADE,
    FOREIGN KEY (note,parent) REFERENCES readings(note,number),
    CHECK ((number=1 AND parent IS NULL) OR parent=number-1)
) STRICT;

CREATE TABLE choices (
    session TEXT NOT NULL,
    proposal TEXT NOT NULL,
    note TEXT NOT NULL,
    number INTEGER NOT NULL,
    replacement TEXT,
    PRIMARY KEY (session,proposal),
    UNIQUE (note,number),
    FOREIGN KEY (session,proposal) REFERENCES proposals(session,id) ON DELETE CASCADE,
    FOREIGN KEY (note,number) REFERENCES readings(note,number) ON DELETE CASCADE
) STRICT;
