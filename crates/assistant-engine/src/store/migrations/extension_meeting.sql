-- Registered migration 35; never edit it, add a new migration instead.
-- A rendez-vous of an approved extension is a mission: the same clock, claim, coalescing of missed
-- hours and task per firing as every other. Written in the transaction that records the approval.
-- cron keeps it at the hour of the manifest in the owner's zone; paused is the owner's own stop,
-- apart from the stop of a version that no longer declares it. A table of its own, as for
-- mission_display: adding a column to mission makes SQLite check the table through a statement the
-- migration authorizer refuses.
CREATE TABLE mission_meeting (
    mission_id TEXT PRIMARY KEY NOT NULL REFERENCES mission(id),
    extension_id TEXT NOT NULL,
    name TEXT NOT NULL,
    cron TEXT NOT NULL,
    paused INTEGER NOT NULL CHECK (paused IN (0, 1)),
    UNIQUE (extension_id, name)
) STRICT;
