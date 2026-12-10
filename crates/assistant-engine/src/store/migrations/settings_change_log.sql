-- Registered migration 9; never edit it, add a new migration instead.
CREATE TABLE change_log (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    entity_type TEXT NOT NULL,
    revision INTEGER NOT NULL,
    projection TEXT NOT NULL
) STRICT;
