-- Registered migration 21; never edit it, add a new migration instead.
-- A workflow's cross-run keyed membership: one row per key the workflow added to a named set,
-- scoped to the workflow id across all its versions. `seq` gives insertion order and the index
-- serves the per-set bound check and oldest-first eviction; `UNIQUE (workflow_id, set_name, key)`
-- makes adding an existing key a no-op. `added_at` is the inserting run's time as RFC 3339 UTC
-- and `run_id` names the run that added it.
CREATE TABLE seen_key (
    seq INTEGER PRIMARY KEY,
    workflow_id TEXT NOT NULL,
    set_name TEXT NOT NULL,
    key TEXT NOT NULL,
    added_at TEXT NOT NULL,
    run_id TEXT NOT NULL,
    UNIQUE (workflow_id, set_name, key)
) STRICT;
CREATE INDEX seen_key_order ON seen_key(workflow_id, set_name, seq);
