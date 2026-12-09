-- Engine-generated instants are UTC Unix milliseconds; occurred is sender text.
CREATE TABLE source (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    cursor TEXT,
    health TEXT NOT NULL DEFAULT 'unknown' CHECK (health IN ('unknown', 'checked', 'could_not_check')),
    last_success INTEGER,
    last_error TEXT,
    configuration TEXT NOT NULL DEFAULT '{}'
) STRICT;

CREATE TABLE event (
    admission_id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id TEXT NOT NULL REFERENCES source(id),
    event_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    kind_version INTEGER NOT NULL CHECK (kind_version > 0),
    trust TEXT NOT NULL,
    occurred TEXT NOT NULL,
    received INTEGER NOT NULL,
    admission_sequence INTEGER NOT NULL UNIQUE CHECK (admission_sequence > 0),
    content_hash TEXT NOT NULL CHECK (length(content_hash) > 0),
    payload TEXT,
    evidence TEXT,
    UNIQUE (source_id, event_id)
) STRICT;

CREATE TABLE event_conflict (
    id INTEGER PRIMARY KEY,
    admission_id INTEGER NOT NULL REFERENCES event(admission_id),
    original_hash TEXT NOT NULL CHECK (length(original_hash) > 0),
    conflicting_hash TEXT NOT NULL CHECK (length(conflicting_hash) > 0),
    received INTEGER NOT NULL,
    original_content TEXT,
    conflicting_content TEXT
) STRICT;

-- The definitions migration must provide workflow(id) and a unique
-- definition_version(target_kind, target_id, version) key.
CREATE TABLE subscription (
    workflow_id TEXT NOT NULL REFERENCES workflow(id),
    kind TEXT NOT NULL,
    kind_version INTEGER NOT NULL CHECK (kind_version > 0),
    definition_kind TEXT NOT NULL DEFAULT 'event_kind' CHECK (definition_kind = 'event_kind'),
    condition TEXT,
    PRIMARY KEY (kind, kind_version, workflow_id),
    FOREIGN KEY (definition_kind, kind, kind_version)
        REFERENCES definition_version(target_kind, target_id, version)
) STRICT;

CREATE TABLE run (
    id TEXT PRIMARY KEY NOT NULL,
    event_admission_id INTEGER REFERENCES event(admission_id),
    workflow_id TEXT NOT NULL REFERENCES workflow(id),
    definition_kind TEXT NOT NULL DEFAULT 'workflow' CHECK (definition_kind = 'workflow'),
    definition_version INTEGER,
    state TEXT NOT NULL CHECK (state IN ('held', 'queued', 'running', 'waiting', 'succeeded', 'failed', 'timed_out', 'stopped', 'cancelled')),
    admission_sequence INTEGER NOT NULL CHECK (admission_sequence > 0),
    claim_owner TEXT,
    claim_generation INTEGER NOT NULL DEFAULT 0 CHECK (claim_generation >= 0),
    claim_expiry INTEGER,
    next_node TEXT,
    iteration INTEGER NOT NULL DEFAULT 0 CHECK (iteration >= 0),
    wait_reason TEXT,
    cancel_requested INTEGER NOT NULL DEFAULT 0 CHECK (cancel_requested IN (0, 1)),
    call_depth INTEGER NOT NULL DEFAULT 0 CHECK (call_depth BETWEEN 0 AND 5),
    parent_run_id TEXT REFERENCES run(id),
    owning_task_id TEXT,
    remaining_allowance_ms INTEGER CHECK (remaining_allowance_ms >= 0),
    failure_cause TEXT,
    finished_sequence INTEGER,
    finished_at INTEGER,
    CHECK (state <> 'held' OR definition_version IS NULL),
    CHECK (definition_version IS NOT NULL OR state IN ('held', 'stopped', 'cancelled')),
    CHECK (remaining_allowance_ms IS NOT NULL OR state IN ('held', 'stopped', 'cancelled')),
    CHECK ((claim_owner IS NULL) = (claim_expiry IS NULL)),
    FOREIGN KEY (definition_kind, workflow_id, definition_version)
        REFERENCES definition_version(target_kind, target_id, version),
    UNIQUE (event_admission_id, workflow_id)
) STRICT;

CREATE INDEX event_conflict_by_admission ON event_conflict(admission_id);
CREATE INDEX subscription_by_workflow ON subscription(workflow_id);
CREATE INDEX run_by_state_admission ON run(state, admission_sequence);
CREATE INDEX run_by_claim_expiry ON run(claim_expiry) WHERE claim_expiry IS NOT NULL;
