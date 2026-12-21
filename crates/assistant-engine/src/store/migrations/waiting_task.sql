-- Registered migration 8; never edit it, add a new migration instead.
-- Index for equality lookup of one declared waiting key.
CREATE TABLE waiting_task_key (
    task_id TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (task_id, key)
) STRICT;
CREATE INDEX waiting_task_key_lookup ON waiting_task_key(key, value, task_id);
CREATE TABLE task_receipt (
    task_id TEXT NOT NULL REFERENCES task(id),
    evidence TEXT NOT NULL CHECK (length(evidence) > 0),
    PRIMARY KEY (task_id, evidence)
) STRICT;
