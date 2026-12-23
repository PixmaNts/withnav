-- Registered migration 33; never edit it, add a new migration instead.
-- Displays the owner keeps from a conversation, on Today or on a page of their own. answer is what
-- is shown now; recipe holds what makes a new one (the block layout, the reads, the question) and
-- is NULL for a dated copy. A failed refresh leaves answer alone and says why it is not newer.
CREATE TABLE kept_display (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    place TEXT NOT NULL CHECK (place IN ('today', 'page')),
    mode TEXT NOT NULL CHECK (mode IN ('as_is', 'recomputed', 'asked')),
    answer TEXT NOT NULL CHECK (json_valid(answer)),
    recipe TEXT CHECK (recipe IS NULL OR json_valid(recipe)),
    persona TEXT NOT NULL,
    conversation TEXT NOT NULL,
    call TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    read_at INTEGER NOT NULL,
    failed_at INTEGER,
    failure TEXT,
    CHECK ((mode = 'as_is') = (recipe IS NULL)),
    CHECK ((failed_at IS NULL) = (failure IS NULL))
) STRICT;
-- A display asked again is a mission: same clock, same task per firing, same pause and restore.
-- cron and zone keep it at the hour the owner chose when the clocks change; the mission's
-- interval_ms is then only its usual length. A table of its own: adding a column to mission makes
-- SQLite check the table through a statement the migration authorizer refuses. display_id is no
-- foreign key: a removed display leaves its stopped mission in the owner's list.
CREATE TABLE mission_display (
    mission_id TEXT PRIMARY KEY NOT NULL REFERENCES mission(id),
    display_id TEXT NOT NULL,
    cron TEXT NOT NULL,
    zone TEXT NOT NULL
) STRICT;
CREATE INDEX mission_display_of ON mission_display(display_id);
