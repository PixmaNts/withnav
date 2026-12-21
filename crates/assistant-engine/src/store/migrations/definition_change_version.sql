-- Registered migration 11; never edit it, add a new migration instead.
-- A proposed change points at the immutable numbered version it proposes: the definition is
-- stored once, in definition_version, and the change keeps its digest so an approval can check
-- that the stored bytes are still the ones the owner was shown. The only changes recorded before
-- this migration were demonstration records with no version; they and their cards are dropped.
DELETE FROM card WHERE change_id IS NOT NULL;
DELETE FROM definition_change;
DROP TABLE definition_change;
CREATE TABLE definition_change (
    id TEXT PRIMARY KEY NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('workflow', 'persona', 'input', 'event_kind', 'extension')),
    target_id TEXT NOT NULL,
    base_version INTEGER,
    proposed_version INTEGER NOT NULL CHECK (proposed_version > 0),
    proposed_hash TEXT NOT NULL CHECK (length(proposed_hash) = 64 AND proposed_hash NOT GLOB '*[^0-9a-f]*'),
    FOREIGN KEY (target_kind, target_id, base_version)
        REFERENCES definition_version(target_kind, target_id, version),
    FOREIGN KEY (target_kind, target_id, proposed_version)
        REFERENCES definition_version(target_kind, target_id, version),
    UNIQUE (target_kind, target_id, proposed_version)
) STRICT;
