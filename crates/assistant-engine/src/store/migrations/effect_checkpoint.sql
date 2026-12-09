-- Unregistered: definition and effect schema assembly must assign its migration number.
CREATE TABLE effect_checkpoint (
    effect_id TEXT PRIMARY KEY NOT NULL REFERENCES effect(id),
    node_result TEXT NOT NULL,
    next_node TEXT NOT NULL,
    next_iteration INTEGER NOT NULL CHECK (next_iteration >= 0),
    remaining_ms INTEGER NOT NULL CHECK (remaining_ms >= 0)
) STRICT;
