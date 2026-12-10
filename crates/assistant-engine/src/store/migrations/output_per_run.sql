-- Registered migration 10; never edit it, add a new migration instead.
-- A run writes each declared output once: the validator refuses a second write on one route, and
-- this index refuses it at commit too, so a replayed checkpoint can never add a second value.
CREATE UNIQUE INDEX output_by_run_name ON output(run_id, name);
