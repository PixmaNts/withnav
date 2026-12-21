-- Registered migration 15; never edit it, add a new migration instead.
-- Missions the owner schedules: at each deadline the host runs one turn of a persona on goal,
-- once (interval_ms NULL) or every interval_ms from next_due. Only the owner schedules one.
-- A firing is claimed in one transaction with the task tracking it (last_task_id), before any
-- model is called; a firing due while that task still runs is skipped, a missed one coalesced.
-- Stopping a mission (state 'stopped') ends its future firings, never a task already started.
CREATE TABLE mission (
    id TEXT PRIMARY KEY NOT NULL,
    persona TEXT NOT NULL,
    title TEXT NOT NULL,
    goal TEXT NOT NULL,
    interval_ms INTEGER CHECK (interval_ms IS NULL OR interval_ms >= 60000),
    next_due INTEGER,
    state TEXT NOT NULL CHECK (state IN ('active', 'done', 'stopped')),
    created_at INTEGER NOT NULL,
    last_task_id TEXT REFERENCES task(id),
    last_fired_at INTEGER,
    CHECK ((state = 'active') = (next_due IS NOT NULL)),
    CHECK ((last_task_id IS NULL) = (last_fired_at IS NULL))
) STRICT;
CREATE INDEX mission_due ON mission(next_due) WHERE state = 'active';
