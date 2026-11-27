-- Notes schema
CREATE TABLE notes (
    id INTEGER PRIMARY KEY,
    body TEXT NOT NULL,
    done BOOLEAN DEFAULT FALSE
);

CREATE VIEW open_notes AS SELECT id, body FROM notes WHERE done = FALSE;

BEGIN;
UPDATE notes SET done = TRUE WHERE id = 1;
DELETE FROM notes WHERE body LIKE '%todo%';
END;

DROP TABLE IF EXISTS old_notes;
