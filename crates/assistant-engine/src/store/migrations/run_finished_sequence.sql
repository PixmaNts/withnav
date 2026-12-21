-- Registered migration 22; never edit it, add a new migration instead.
-- A run's place in finish order: the sequence `finish_run` stamps when the run ends. The
-- partial index serves the notification loop's read of finished runs after a cursor, oldest
-- first, and the MAX lookup for the next sequence and a first-time cursor without scanning
-- runs that have not finished.
CREATE INDEX run_by_finished_sequence ON run(finished_sequence) WHERE finished_sequence IS NOT NULL;
