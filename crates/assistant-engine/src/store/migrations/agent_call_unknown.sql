-- A call whose server may have done it, with no usable answer: the turn goes on, so it is neither
-- an error (nothing was done) nor interrupted (the step stops there).
CREATE TABLE agent_call_new (
    run_id TEXT NOT NULL REFERENCES run(id),
    step_id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    iteration INTEGER NOT NULL CHECK (iteration >= 0),
    tool TEXT NOT NULL,
    read_only INTEGER NOT NULL CHECK (read_only IN (0, 1)),
    dispatched_at INTEGER NOT NULL,
    settled_at INTEGER,
    outcome TEXT CHECK (outcome IN ('ok', 'error', 'denied', 'interrupted', 'unknown')),
    CHECK ((settled_at IS NULL) = (outcome IS NULL)),
    PRIMARY KEY (run_id, step_id, seq)
) STRICT;
INSERT INTO agent_call_new SELECT * FROM agent_call;
DROP TABLE agent_call;
ALTER TABLE agent_call_new RENAME TO agent_call;
