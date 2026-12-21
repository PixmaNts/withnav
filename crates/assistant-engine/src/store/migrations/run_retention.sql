-- Registered migration 32; never edit it, add a new migration instead.
-- The runs whose detail the retention purge erased, and when. The run row itself stays: this mark
-- is what lets a reader say "erased" instead of showing a run that wrote nothing.
CREATE TABLE run_erasure (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES run(id),
    erased_at INTEGER NOT NULL
) STRICT;
-- The last completed purge and the one under way. `running_runs` counts the runs erased since the
-- last completion, in the transaction that erases them, so a purge interrupted between two
-- batches goes on counting where it stopped.
CREATE TABLE retention_pass (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    running_runs INTEGER NOT NULL DEFAULT 0 CHECK (running_runs >= 0),
    finished_at INTEGER,
    runs INTEGER CHECK (runs >= 0),
    CHECK ((finished_at IS NULL) = (runs IS NULL))
) STRICT;
INSERT INTO retention_pass (singleton) VALUES (1);
-- A run stopped because the outcome of an outside call is unknown records no end. Its age counts
-- from the first purge that found it ended, which is never earlier than its real end.
CREATE TABLE run_end_seen (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES run(id),
    seen_at INTEGER NOT NULL
) STRICT;
