-- Registered migration 26; never edit it, add a new migration instead.
-- Link a parent step to its admitted child without changing existing run or call rows.
CREATE TABLE nested_call (
    parent_run_id TEXT NOT NULL REFERENCES run(id),
    step_id TEXT NOT NULL,
    child_run_id TEXT NOT NULL UNIQUE REFERENCES run(id),
    depth INTEGER NOT NULL CHECK (depth BETWEEN 1 AND 5),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (parent_run_id, step_id)
) STRICT;
