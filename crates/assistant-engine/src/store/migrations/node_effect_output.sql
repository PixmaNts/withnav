-- Engine-generated instants and normalized triggering times are Unix milliseconds.
CREATE TABLE node_result (
    run_id TEXT NOT NULL REFERENCES run(id),
    node_id TEXT NOT NULL,
    iteration INTEGER NOT NULL CHECK (iteration >= 0),
    result TEXT,
    masked_input TEXT,
    model TEXT,
    input_tokens INTEGER CHECK (input_tokens >= 0),
    output_tokens INTEGER CHECK (output_tokens >= 0),
    cost TEXT,
    duration_ms INTEGER CHECK (duration_ms >= 0),
    PRIMARY KEY (run_id, node_id, iteration)
) STRICT;

CREATE TABLE effect (
    id TEXT PRIMARY KEY NOT NULL,
    run_id TEXT REFERENCES run(id),
    node_id TEXT,
    iteration INTEGER CHECK (iteration >= 0),
    attempt INTEGER CHECK (attempt >= 0),
    -- The kanban schema owns task(id); task_id and incident_task_id need foreign keys at assembly.
    task_id TEXT,
    session_id TEXT,
    call_id TEXT,
    effect_class TEXT NOT NULL CHECK (effect_class IN ('read', 'idempotent', 'verifiable', 'non_idempotent')),
    state TEXT NOT NULL CHECK (state IN ('intent', 'dispatching', 'sent', 'failed', 'refused', 'unknown')),
    message_id TEXT,
    sending_account TEXT,
    incident_task_id TEXT UNIQUE,
    arguments TEXT,
    outcome TEXT,
    CHECK (
        (run_id IS NOT NULL AND node_id IS NOT NULL AND iteration IS NOT NULL AND attempt IS NOT NULL
         AND task_id IS NULL AND session_id IS NULL AND call_id IS NULL)
        OR
        (run_id IS NULL AND node_id IS NULL AND iteration IS NULL AND attempt IS NULL
         AND task_id IS NOT NULL AND session_id IS NOT NULL AND call_id IS NOT NULL)
    )
) STRICT;

CREATE UNIQUE INDEX effect_run_key ON effect(run_id, node_id, iteration, attempt) WHERE run_id IS NOT NULL;
CREATE UNIQUE INDEX effect_task_key ON effect(task_id, session_id, call_id) WHERE task_id IS NOT NULL;

CREATE TABLE output (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id TEXT NOT NULL REFERENCES run(id),
    workflow_id TEXT NOT NULL REFERENCES workflow(id),
    name TEXT NOT NULL,
    triggering_time INTEGER NOT NULL,
    admission_sequence INTEGER NOT NULL CHECK (admission_sequence > 0),
    schema_version INTEGER NOT NULL CHECK (schema_version > 0),
    expires_at INTEGER,
    value TEXT
) STRICT;

CREATE INDEX output_latest ON output(workflow_id, name, triggering_time DESC, admission_sequence DESC);
