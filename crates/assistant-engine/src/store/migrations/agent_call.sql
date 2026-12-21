CREATE TABLE agent_call (
    run_id TEXT NOT NULL REFERENCES run(id),
    step_id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    iteration INTEGER NOT NULL CHECK (iteration >= 0),
    tool TEXT NOT NULL,
    read_only INTEGER NOT NULL CHECK (read_only IN (0, 1)),
    dispatched_at INTEGER NOT NULL,
    settled_at INTEGER,
    outcome TEXT CHECK (outcome IN ('ok', 'error', 'denied', 'interrupted')),
    CHECK ((settled_at IS NULL) = (outcome IS NULL)),
    PRIMARY KEY (run_id, step_id, seq)
) STRICT;
