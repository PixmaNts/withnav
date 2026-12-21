-- Registered migration 14; never edit it, add a new migration instead.
-- Passive reminders: a timer fires once (interval_ms NULL) or every interval_ms from next_due,
-- and each firing leaves a notice the owner reads and acknowledges. A timer names who set it
-- (the owner, or a persona) and the conversation it was set from, when there was one. Nothing
-- here runs a command or wakes a model.
CREATE TABLE timer (
    id TEXT PRIMARY KEY NOT NULL,
    label TEXT NOT NULL,
    creator_kind TEXT NOT NULL CHECK (creator_kind IN ('owner', 'persona')),
    creator_id TEXT,
    conversation TEXT,
    interval_ms INTEGER CHECK (interval_ms IS NULL OR interval_ms >= 60000),
    next_due INTEGER,
    state TEXT NOT NULL CHECK (state IN ('active', 'done', 'cancelled')),
    created_at INTEGER NOT NULL,
    CHECK ((creator_kind = 'persona') = (creator_id IS NOT NULL)),
    CHECK ((state = 'active') = (next_due IS NOT NULL))
) STRICT;
CREATE INDEX timer_due ON timer(next_due) WHERE state = 'active';

-- One notice per firing the owner has not acknowledged yet: a further firing of the same timer
-- while it is unread is counted in it (occurrences), never a second alert.
CREATE TABLE timer_notice (
    id INTEGER PRIMARY KEY,
    timer_id TEXT NOT NULL REFERENCES timer(id),
    due_at INTEGER NOT NULL,
    fired_at INTEGER NOT NULL,
    occurrences INTEGER NOT NULL CHECK (occurrences >= 1),
    acknowledged_at INTEGER
) STRICT;
CREATE UNIQUE INDEX timer_notice_unread ON timer_notice(timer_id) WHERE acknowledged_at IS NULL;
