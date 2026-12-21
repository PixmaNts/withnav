-- Registered migration 25; never edit it, add a new migration instead.
-- One row per authenticated caller persona and stable request id. The unique key keeps a retried
-- or concurrent call from creating or charging a second run; arguments_hash lets admission refuse
-- a different workflow or arguments reusing that key. The run holds the pinned version, state and
-- outputs, and the call identity row points at it without changing the run table.
CREATE TABLE workflow_call (
    caller_persona TEXT NOT NULL CHECK (length(caller_persona) > 0),
    request_id TEXT NOT NULL CHECK (length(request_id) > 0),
    run_id TEXT NOT NULL UNIQUE REFERENCES run(id),
    arguments_hash TEXT NOT NULL CHECK (length(arguments_hash) > 0),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (caller_persona, request_id)
) STRICT;
