-- Unregistered fixture schema. Integration owns change-log assembly.
CREATE TABLE change_log (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    entity_type TEXT NOT NULL,
    revision INTEGER NOT NULL,
    projection TEXT NOT NULL
) STRICT;
