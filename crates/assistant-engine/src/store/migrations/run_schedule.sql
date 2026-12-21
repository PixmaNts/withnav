-- Registered migration 31; never edit it, add a new migration instead.
-- The deadline of a run parked by a schedule step, persisted with the park so a restart or a
-- downtime still wakes it once at or after that instant, and never before.
CREATE TABLE run_schedule (
    run_id TEXT NOT NULL REFERENCES run(id) ON DELETE CASCADE,
    node_id TEXT NOT NULL,
    iteration INTEGER NOT NULL,
    due_ms INTEGER NOT NULL,
    PRIMARY KEY (run_id, node_id, iteration)
) STRICT;
