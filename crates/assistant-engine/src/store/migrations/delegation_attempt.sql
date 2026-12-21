-- Registered migration 28; never edit it, add a new migration instead.
-- One row per persona task attempt (task and lock generation) and per tool call it started, so
-- an interrupted attempt can tell a call that settled or only read from one whose outside effect
-- is in doubt, even after a crash that lost the turn.
CREATE TABLE delegation_attempt (
    task_id TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK (generation > 0),
    persona TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    outcome TEXT CHECK (outcome IN ('completed', 'stopped', 'outcome_unknown')),
    CHECK ((ended_at IS NULL) = (outcome IS NULL)),
    PRIMARY KEY (task_id, generation)
) STRICT;

CREATE TABLE delegation_attempt_call (
    task_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    call_id TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    read_only INTEGER NOT NULL CHECK (read_only IN (0, 1)),
    dispatched_at INTEGER NOT NULL,
    settled_at INTEGER,
    outcome TEXT CHECK (outcome IN ('ok', 'error', 'interrupted', 'not_started')),
    PRIMARY KEY (task_id, generation, seq),
    FOREIGN KEY (task_id, generation) REFERENCES delegation_attempt(task_id, generation) ON DELETE CASCADE
) STRICT;
