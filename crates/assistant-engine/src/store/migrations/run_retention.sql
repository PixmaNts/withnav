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
-- The end the purge counts from, when the run's own cannot be used: a run stopped on an outside
-- call of unknown outcome records none (dated by the first purge that found it ended), and one
-- that ended while the machine's date was wrong recorded a false one.
CREATE TABLE run_end_seen (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES run(id),
    seen_at INTEGER NOT NULL
) STRICT;
-- The last date of the machine known to be right, and the highest run finish order then. While
-- `suspended_at` is set the date is not believed and nothing is erased: `observed_at` is its last
-- reading and `steady_ms` the running time it has been consistent for, across restarts.
CREATE TABLE retention_clock (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    trusted_at INTEGER,
    trusted_sequence INTEGER NOT NULL DEFAULT 0,
    suspended_at INTEGER,
    observed_at INTEGER,
    steady_ms INTEGER NOT NULL DEFAULT 0 CHECK (steady_ms >= 0),
    CHECK ((suspended_at IS NULL) = (observed_at IS NULL)),
    CHECK (suspended_at IS NULL OR trusted_at IS NOT NULL)
) STRICT;
-- An existing database starts from the most recent instant it recorded. Read here, before the
-- engine writes anything: a machine booting with a wrong date would otherwise vouch for itself
-- with its first event. NULL when nothing was ever recorded, and then nothing can be erased.
INSERT INTO retention_clock (singleton, trusted_at, trusted_sequence)
SELECT 1,
    (SELECT MAX(at) FROM (
        SELECT MAX(received) AS at FROM event
        UNION ALL SELECT MAX(received) FROM event_conflict
        UNION ALL SELECT MAX(finished_at) FROM run
        UNION ALL SELECT MAX(changed_at) FROM settings_audit
        UNION ALL SELECT MAX(created_at) FROM card
        UNION ALL SELECT MAX(answered_at) FROM card
        UNION ALL SELECT MAX(applied_at) FROM card
        UNION ALL SELECT MAX(created_at) FROM workflow_call
        UNION ALL SELECT MAX(settled_at) FROM agent_call
        UNION ALL SELECT MAX(created_at) FROM timer
        UNION ALL SELECT MAX(fired_at) FROM timer_notice
        UNION ALL SELECT MAX(created_at) FROM mission
        UNION ALL SELECT MAX(last_fired_at) FROM mission
        UNION ALL SELECT MAX(started_at) FROM delegation_attempt
        UNION ALL SELECT MAX(ended_at) FROM delegation_attempt)),
    COALESCE((SELECT MAX(finished_sequence) FROM run), 0);
