-- The engine's database, whole. A base of another number is refused, never converted: any change
-- here must change SCHEMA_VERSION in store/mod.rs.
-- Instants are UTC Unix milliseconds. Owners named by (kind, id) are checked by the store.

-- Definitions and rights

-- Every definition, numbered and immutable; a change points at the version it proposes.
CREATE TABLE definition_version (
    target_kind TEXT NOT NULL CHECK (target_kind IN ('workflow', 'persona', 'input', 'event_kind', 'source', 'extension')),
    target_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    content_hash TEXT NOT NULL CHECK (length(content_hash) > 0),
    definition TEXT NOT NULL,
    PRIMARY KEY (target_kind, target_id, version)
) STRICT;

CREATE TABLE definition_change (
    id TEXT PRIMARY KEY NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('workflow', 'persona', 'input', 'event_kind', 'source', 'extension')),
    target_id TEXT NOT NULL,
    base_version INTEGER,
    proposed_version INTEGER NOT NULL CHECK (proposed_version > 0),
    proposed_hash TEXT NOT NULL CHECK (length(proposed_hash) = 64 AND proposed_hash NOT GLOB '*[^0-9a-f]*'),
    FOREIGN KEY (target_kind, target_id, base_version)
        REFERENCES definition_version(target_kind, target_id, version),
    FOREIGN KEY (target_kind, target_id, proposed_version)
        REFERENCES definition_version(target_kind, target_id, version),
    UNIQUE (target_kind, target_id, proposed_version)
) STRICT;

CREATE TABLE persona (
    id TEXT PRIMARY KEY NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('enabled', 'paused')),
    definition_kind TEXT NOT NULL DEFAULT 'persona' CHECK (definition_kind = 'persona'),
    active_version INTEGER,
    FOREIGN KEY (definition_kind, id, active_version)
        REFERENCES definition_version(target_kind, target_id, version)
) STRICT;

CREATE TABLE workflow (
    id TEXT PRIMARY KEY NOT NULL,
    persona_id TEXT,
    mode TEXT NOT NULL CHECK (mode IN ('parallel', 'queued')),
    state TEXT NOT NULL CHECK (state IN ('enabled', 'disabled', 'invalid')),
    definition_kind TEXT NOT NULL DEFAULT 'workflow' CHECK (definition_kind = 'workflow'),
    active_version INTEGER,
    failure_streak INTEGER NOT NULL DEFAULT 0 CHECK (failure_streak >= 0),
    FOREIGN KEY (definition_kind, id, active_version)
        REFERENCES definition_version(target_kind, target_id, version),
    FOREIGN KEY (persona_id) REFERENCES persona(id)
) STRICT;

-- No row: never paused. `revision` orders pause and resume; `admission_watermark` moves with
-- each admission made while paused, so a resume preview read before one is seen as stale.
CREATE TABLE workflow_pause_control (
    workflow_id TEXT PRIMARY KEY NOT NULL REFERENCES workflow(id),
    paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    admission_watermark INTEGER NOT NULL DEFAULT 0 CHECK (admission_watermark >= 0)
) STRICT;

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

CREATE INDEX subscription_by_workflow ON subscription(workflow_id);

-- What a call step was approved against, whatever the callee declares later.
CREATE TABLE workflow_call_output_contract (
    workflow_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    outputs TEXT NOT NULL,
    PRIMARY KEY (workflow_id, version, step_id)
) STRICT;

CREATE TABLE grant_right (
    id TEXT PRIMARY KEY NOT NULL,
    holder_kind TEXT NOT NULL,
    holder_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    right_name TEXT NOT NULL,
    provenance TEXT NOT NULL CHECK (provenance IN ('definition', 'card')),
    definition_kind TEXT,
    definition_id TEXT,
    definition_version INTEGER,
    card_id TEXT,
    task_id TEXT,
    expires_at INTEGER,
    revoked_at INTEGER,
    conditions TEXT,
    CHECK (
        (provenance = 'definition' AND definition_kind IS NOT NULL AND definition_id IS NOT NULL
         AND definition_version IS NOT NULL AND card_id IS NULL AND task_id IS NULL)
        OR
        (provenance = 'card' AND holder_kind = 'persona' AND definition_kind IS NULL AND definition_id IS NULL
         AND definition_version IS NULL AND card_id IS NOT NULL AND expires_at IS NOT NULL)
    ),
    FOREIGN KEY (definition_kind, definition_id, definition_version)
        REFERENCES definition_version(target_kind, target_id, version)
) STRICT;

CREATE INDEX grant_by_expiry ON grant_right(expires_at) WHERE expires_at IS NOT NULL;

CREATE INDEX grant_by_holder ON grant_right(holder_kind, holder_id, target_kind, target_id, right_name);

-- Sources and events

CREATE TABLE source (
    id TEXT PRIMARY KEY NOT NULL,
    kind TEXT NOT NULL,
    cursor TEXT,
    health TEXT NOT NULL DEFAULT 'unknown' CHECK (health IN ('unknown', 'checked', 'could_not_check')),
    last_success INTEGER,
    last_error TEXT,
    configuration TEXT NOT NULL DEFAULT '{}'
) STRICT;

-- `occurred` is the sender's own text.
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

CREATE INDEX event_conflict_by_admission ON event_conflict(admission_id);

-- One read-only mailbox folder: `floor` is the instant before which mail is never taken in,
-- `baseline` the reader's last enumeration (JSON).
CREATE TABLE mail_intake (
    source_id TEXT PRIMARY KEY NOT NULL REFERENCES source(id),
    floor INTEGER NOT NULL,
    baseline TEXT,
    last_poll INTEGER,
    failures INTEGER NOT NULL DEFAULT 0 CHECK (failures >= 0)
) STRICT;

-- A digest of each message, never its content. The same id read with another content keeps the
-- first and counts in `conflicts`.
CREATE TABLE mail_intake_message (
    source_id TEXT NOT NULL REFERENCES source(id),
    message_id TEXT NOT NULL,
    position TEXT NOT NULL,
    received_at INTEGER NOT NULL,
    digest TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('awaiting_filter', 'passed', 'set_aside')),
    first_seen INTEGER NOT NULL,
    conflicts INTEGER NOT NULL DEFAULT 0 CHECK (conflicts >= 0),
    PRIMARY KEY (source_id, message_id)
) STRICT;

CREATE INDEX mail_intake_position ON mail_intake_message(source_id, position);

-- Why a message was set aside (a fixed text of the filter, never mail content).
CREATE TABLE mail_screening (
    source_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    screened_at INTEGER NOT NULL,
    reason TEXT,
    review_ref TEXT,
    dismissed_at INTEGER,
    PRIMARY KEY (source_id, message_id),
    FOREIGN KEY (source_id, message_id) REFERENCES mail_intake_message(source_id, message_id),
    CHECK ((reason IS NULL) = (review_ref IS NULL)),
    CHECK (dismissed_at IS NULL OR review_ref IS NOT NULL)
) STRICT;

CREATE UNIQUE INDEX mail_screening_review_ref ON mail_screening(source_id, review_ref) WHERE review_ref IS NOT NULL;

-- A message with a row here is finished: an invoice event, or explicitly none.
CREATE TABLE mail_extraction (
    source_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    extracted_at INTEGER NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome IN ('invoice', 'not_invoice')),
    admission_id INTEGER REFERENCES event(admission_id),
    PRIMARY KEY (source_id, message_id),
    FOREIGN KEY (source_id, message_id) REFERENCES mail_intake_message(source_id, message_id),
    CHECK ((outcome = 'invoice') = (admission_id IS NOT NULL))
) STRICT;

-- Runs and their calls

-- `finished_sequence` is the place in finish order, read by the notification loop.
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

CREATE INDEX run_by_claim_expiry ON run(claim_expiry) WHERE claim_expiry IS NOT NULL;

CREATE INDEX run_by_finished_sequence ON run(finished_sequence) WHERE finished_sequence IS NOT NULL;

CREATE INDEX run_by_state_admission ON run(state, admission_sequence);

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

CREATE UNIQUE INDEX output_by_run_name ON output(run_id, name);

CREATE INDEX output_latest ON output(workflow_id, name, triggering_time DESC, admission_sequence DESC);

-- A named set a workflow keeps across runs and versions; `seq` evicts the oldest first.
CREATE TABLE seen_key (
    seq INTEGER PRIMARY KEY,
    workflow_id TEXT NOT NULL,
    set_name TEXT NOT NULL,
    key TEXT NOT NULL,
    added_at TEXT NOT NULL,
    run_id TEXT NOT NULL,
    UNIQUE (workflow_id, set_name, key)
) STRICT;

CREATE INDEX seen_key_order ON seen_key(workflow_id, set_name, seq);

-- The deadline of a run parked by a schedule step.
CREATE TABLE run_schedule (
    run_id TEXT NOT NULL REFERENCES run(id) ON DELETE CASCADE,
    node_id TEXT NOT NULL,
    iteration INTEGER NOT NULL,
    due_ms INTEGER NOT NULL,
    PRIMARY KEY (run_id, node_id, iteration)
) STRICT;

CREATE TABLE nested_call (
    parent_run_id TEXT NOT NULL REFERENCES run(id),
    step_id TEXT NOT NULL,
    child_run_id TEXT NOT NULL UNIQUE REFERENCES run(id),
    depth INTEGER NOT NULL CHECK (depth BETWEEN 1 AND 5),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (parent_run_id, step_id)
) STRICT;

-- One row per caller and request id, so a retried call never makes a second run.
CREATE TABLE workflow_call (
    caller_persona TEXT NOT NULL CHECK (length(caller_persona) > 0),
    request_id TEXT NOT NULL CHECK (length(request_id) > 0),
    run_id TEXT NOT NULL UNIQUE REFERENCES run(id),
    arguments_hash TEXT NOT NULL CHECK (length(arguments_hash) > 0),
    created_at INTEGER NOT NULL,
    PRIMARY KEY (caller_persona, request_id)
) STRICT;

-- 'unknown': the server may have done it and gave no usable answer; the step goes on.
CREATE TABLE agent_call (
    run_id TEXT NOT NULL REFERENCES run(id),
    step_id TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    iteration INTEGER NOT NULL CHECK (iteration >= 0),
    tool TEXT NOT NULL,
    read_only INTEGER NOT NULL CHECK (read_only IN (0, 1)),
    dispatched_at INTEGER NOT NULL,
    settled_at INTEGER,
    outcome TEXT CHECK (outcome IN ('ok', 'error', 'denied', 'interrupted', 'unknown')),
    CHECK ((settled_at IS NULL) = (outcome IS NULL)),
    PRIMARY KEY (run_id, step_id, seq)
) STRICT;

-- A call that acts outside, of a run step or of a task session.
CREATE TABLE effect (
    id TEXT PRIMARY KEY NOT NULL,
    run_id TEXT REFERENCES run(id),
    node_id TEXT,
    iteration INTEGER CHECK (iteration >= 0),
    attempt INTEGER CHECK (attempt >= 0),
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

CREATE TABLE effect_checkpoint (
    effect_id TEXT PRIMARY KEY NOT NULL REFERENCES effect(id),
    node_result TEXT NOT NULL,
    next_node TEXT NOT NULL,
    next_iteration INTEGER NOT NULL CHECK (next_iteration >= 0),
    remaining_ms INTEGER NOT NULL CHECK (remaining_ms >= 0)
) STRICT;

-- Retention

-- The run row stays: this mark says "erased" rather than a run that wrote nothing.
CREATE TABLE run_erasure (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES run(id),
    erased_at INTEGER NOT NULL
) STRICT;

-- The end the purge counts from when the run's own is missing or was recorded under a wrong date.
CREATE TABLE run_end_seen (
    run_id TEXT PRIMARY KEY NOT NULL REFERENCES run(id),
    seen_at INTEGER NOT NULL
) STRICT;

CREATE TABLE retention_pass (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    running_runs INTEGER NOT NULL DEFAULT 0 CHECK (running_runs >= 0),
    finished_at INTEGER,
    runs INTEGER CHECK (runs >= 0),
    CHECK ((finished_at IS NULL) = (runs IS NULL))
) STRICT;

-- The last date known to be right. While `suspended_at` is set, nothing is erased.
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

-- Cards: authorization requests

-- About a structural change or one step iteration; answered once, applied once.
CREATE TABLE card (
    id TEXT PRIMARY KEY NOT NULL,
    request_id TEXT NOT NULL UNIQUE,
    change_id TEXT REFERENCES definition_change(id),
    run_id TEXT REFERENCES run(id),
    node_id TEXT,
    iteration INTEGER CHECK (iteration >= 0),
    binding TEXT NOT NULL CHECK (length(binding) = 64 AND binding NOT GLOB '*[^0-9a-f]*'),
    request TEXT NOT NULL,
    options TEXT NOT NULL,
    urgent INTEGER NOT NULL CHECK (urgent IN (0, 1)),
    state TEXT NOT NULL CHECK (state IN ('pending', 'approved', 'refused', 'expired', 'withdrawn')),
    created_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL CHECK (expires_at > created_at),
    answered_at INTEGER,
    answer TEXT,
    surface TEXT CHECK (surface IN ('telegram', 'web')),
    applied_at INTEGER,
    replaced_by TEXT REFERENCES card(id),
    CHECK ((change_id IS NULL) <> (run_id IS NULL)),
    CHECK ((run_id IS NULL) = (node_id IS NULL) AND (run_id IS NULL) = (iteration IS NULL)),
    CHECK ((state IN ('approved', 'refused')) = (answered_at IS NOT NULL)),
    CHECK ((answered_at IS NULL) = (surface IS NULL)),
    CHECK ((state = 'approved') = (answer IS NOT NULL)),
    CHECK (applied_at IS NULL OR state = 'approved'),
    CHECK (answered_at IS NULL OR answered_at < expires_at),
    CHECK (replaced_by IS NULL OR state = 'withdrawn')
) STRICT;

CREATE INDEX card_pending_by_expiry ON card(expires_at) WHERE state = 'pending';

CREATE UNIQUE INDEX card_pending_step ON card(run_id, node_id, iteration)
    WHERE state = 'pending' AND run_id IS NOT NULL;

CREATE TABLE card_withdrawal (
    card_id TEXT PRIMARY KEY NOT NULL REFERENCES card(id),
    reason TEXT NOT NULL CHECK (reason IN ('replaced', 'stale_base', 'invalidated', 'run_cancelled'))
) STRICT;

CREATE TRIGGER card_withdrawal_of_withdrawn BEFORE INSERT ON card_withdrawal
WHEN (SELECT state FROM card WHERE id = NEW.card_id) IS NOT 'withdrawn'
BEGIN
    SELECT RAISE(ABORT, 'only a withdrawn card has a withdrawal reason');
END;

-- Tasks and their automatic start

CREATE TABLE task (
    id TEXT PRIMARY KEY NOT NULL,
    title TEXT NOT NULL,
    description TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('task', 'suggestion', 'incident')),
    category TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('todo', 'running', 'waiting', 'blocked', 'done', 'failure', 'cancelled')),
    assignee_kind TEXT NOT NULL CHECK (assignee_kind IN ('owner', 'unassigned', 'persona')),
    assignee_id TEXT,
    creator_kind TEXT NOT NULL CHECK (creator_kind IN ('owner', 'persona', 'workflow', 'watchdog', 'effect_recovery', 'workflow_failure')),
    creator_id TEXT,
    parent_id TEXT REFERENCES task(id),
    required_rights TEXT NOT NULL,
    due_at INTEGER,
    expires_at INTEGER,
    data TEXT,
    source_label TEXT,
    result TEXT,
    evidence TEXT NOT NULL,
    waiting_for TEXT,
    block_reason TEXT,
    wake_reason TEXT,
    lock_owner TEXT,
    lock_expiry INTEGER,
    last_lock_generation INTEGER NOT NULL DEFAULT 0 CHECK (last_lock_generation >= 0),
    ever_terminal INTEGER NOT NULL DEFAULT 0 CHECK (ever_terminal IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    interrupted_task_id TEXT REFERENCES task(id),
    interrupted_generation INTEGER CHECK (interrupted_generation > 0),
    CHECK ((assignee_kind = 'persona') = (assignee_id IS NOT NULL)),
    CHECK ((lock_owner IS NULL) = (lock_expiry IS NULL)),
    CHECK (state NOT IN ('done', 'failure', 'cancelled') OR ever_terminal = 1),
    CHECK (lock_owner IS NULL OR (state = 'running' AND last_lock_generation > 0)),
    CHECK ((kind = 'incident') = (creator_kind IN ('watchdog', 'effect_recovery', 'workflow_failure'))),
    CHECK ((creator_kind IN ('persona', 'workflow')) = (creator_id IS NOT NULL)),
    CHECK ((interrupted_task_id IS NULL) = (interrupted_generation IS NULL)),
    CHECK (creator_kind <> 'watchdog' OR interrupted_task_id IS NOT NULL),
    CHECK (interrupted_task_id IS NULL OR (kind = 'incident' AND creator_kind = 'watchdog' AND interrupted_task_id <> id)),
    CHECK (kind = 'suggestion' OR expires_at IS NULL)
) STRICT;

CREATE UNIQUE INDEX task_interruption_incident ON task(interrupted_task_id, interrupted_generation)
WHERE interrupted_task_id IS NOT NULL;

CREATE TRIGGER task_monotonic_fields BEFORE UPDATE ON task
WHEN NEW.ever_terminal < OLD.ever_terminal OR NEW.last_lock_generation < OLD.last_lock_generation OR NEW.revision < OLD.revision
BEGIN SELECT RAISE(ABORT, 'task monotonic fields cannot decrease'); END;

CREATE TABLE task_receipt (
    task_id TEXT NOT NULL REFERENCES task(id),
    evidence TEXT NOT NULL CHECK (length(evidence) > 0),
    PRIMARY KEY (task_id, evidence)
) STRICT;

-- Held until each `depends_on` task is done.
CREATE TABLE task_dependency (
    task_id TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    depends_on TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, depends_on),
    CHECK (task_id <> depends_on)
) STRICT;

CREATE INDEX task_dependency_depends_on ON task_dependency(depends_on, task_id);

CREATE TABLE task_auto_start (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES task(id)
) STRICT;

-- Title and description come from outside text: shown quoted, never read as instructions.
CREATE TABLE task_external_text (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES task(id)
) STRICT;

-- The result goes to the owner on Telegram when the task is done.
CREATE TABLE task_result_request (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES task(id)
) STRICT;

-- Given to an outside agent: never started again, and one running task per agent.
CREATE TABLE task_agent (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES task(id),
    agent_id TEXT NOT NULL,
    agent_name TEXT NOT NULL,
    mode_wanted TEXT NOT NULL,
    mode_real TEXT,
    version TEXT
) STRICT;

CREATE TABLE waiting_task_key (
    task_id TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (task_id, key)
) STRICT;

CREATE INDEX waiting_task_key_lookup ON waiting_task_key(key, value, task_id);

CREATE TABLE delegation_attempt (
    task_id TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    generation INTEGER NOT NULL CHECK (generation > 0),
    persona TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    started_at INTEGER NOT NULL,
    ended_at INTEGER,
    outcome TEXT CHECK (outcome IN ('completed', 'stopped', 'outcome_unknown')),
    CHECK ((ended_at IS NULL) = (outcome IS NULL)),
    PRIMARY KEY (task_id, generation)
) STRICT;

-- Tells, after a crash, a call that settled or only read from one whose effect is in doubt.
CREATE TABLE delegation_attempt_call (
    task_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    seq INTEGER NOT NULL CHECK (seq > 0),
    call_id TEXT NOT NULL,
    tool_name TEXT NOT NULL,
    read_only INTEGER NOT NULL CHECK (read_only IN (0, 1)),
    dispatched_at INTEGER NOT NULL,
    settled_at INTEGER,
    outcome TEXT CHECK (outcome IN ('ok', 'error', 'interrupted', 'not_started')),
    PRIMARY KEY (task_id, generation, seq),
    FOREIGN KEY (task_id, generation) REFERENCES delegation_attempt(task_id, generation) ON DELETE CASCADE
) STRICT;

CREATE TABLE dispatcher_reservation (
    task_id TEXT PRIMARY KEY REFERENCES task(id),
    generation INTEGER NOT NULL CHECK (generation > 0),
    session_id TEXT NOT NULL UNIQUE,
    persona_id TEXT NOT NULL,
    usage_bucket TEXT NOT NULL,
    started INTEGER NOT NULL DEFAULT 0 CHECK (started IN (0,1))
) STRICT;

CREATE TABLE dispatcher_usage (
    persona_id TEXT NOT NULL,
    bucket TEXT NOT NULL,
    deliveries INTEGER NOT NULL CHECK (deliveries >= 0),
    PRIMARY KEY(persona_id, bucket)
) STRICT;

-- Reminders and missions

-- A passive reminder: it runs nothing and wakes no model.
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

-- A further firing of an unread notice counts in it.
CREATE TABLE timer_notice (
    id INTEGER PRIMARY KEY,
    timer_id TEXT NOT NULL REFERENCES timer(id),
    due_at INTEGER NOT NULL,
    fired_at INTEGER NOT NULL,
    occurrences INTEGER NOT NULL CHECK (occurrences >= 1),
    acknowledged_at INTEGER
) STRICT;

CREATE UNIQUE INDEX timer_notice_unread ON timer_notice(timer_id) WHERE acknowledged_at IS NULL;

-- A firing due while `last_task_id` still runs is skipped; missed ones make one.
CREATE TABLE mission (
    id TEXT PRIMARY KEY NOT NULL,
    persona TEXT NOT NULL,
    title TEXT NOT NULL,
    goal TEXT NOT NULL,
    interval_ms INTEGER CHECK (interval_ms IS NULL OR interval_ms >= 60000),
    next_due INTEGER,
    state TEXT NOT NULL CHECK (state IN ('active', 'done', 'stopped')),
    created_at INTEGER NOT NULL,
    last_task_id TEXT REFERENCES task(id),
    last_fired_at INTEGER,
    CHECK ((state = 'active') = (next_due IS NOT NULL)),
    CHECK ((last_task_id IS NULL) = (last_fired_at IS NULL))
) STRICT;

CREATE INDEX mission_due ON mission(next_due) WHERE state = 'active';

-- `cron` and `zone` keep the hour across clock changes. No foreign key: a removed display leaves
-- its stopped mission listed.
CREATE TABLE mission_display (
    mission_id TEXT PRIMARY KEY NOT NULL REFERENCES mission(id),
    display_id TEXT NOT NULL,
    cron TEXT NOT NULL,
    zone TEXT NOT NULL
) STRICT;

CREATE INDEX mission_display_of ON mission_display(display_id);

CREATE TABLE mission_meeting (
    mission_id TEXT PRIMARY KEY NOT NULL REFERENCES mission(id),
    extension_id TEXT NOT NULL,
    name TEXT NOT NULL,
    cron TEXT NOT NULL,
    paused INTEGER NOT NULL CHECK (paused IN (0, 1)),
    UNIQUE (extension_id, name)
) STRICT;

-- Extensions

-- A removed one keeps its row and versions. `checked_with`: the build whose tests last passed.
CREATE TABLE extension (
    id TEXT PRIMARY KEY NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('enabled', 'suspended', 'removed')),
    definition_kind TEXT NOT NULL DEFAULT 'extension' CHECK (definition_kind = 'extension'),
    active_version INTEGER NOT NULL,
    reason TEXT,
    checked_with TEXT,
    CHECK ((state = 'suspended') = (reason IS NOT NULL)),
    FOREIGN KEY (definition_kind, id, active_version)
        REFERENCES definition_version(target_kind, target_id, version)
) STRICT;

CREATE TABLE extension_file (
    sha256 TEXT PRIMARY KEY NOT NULL CHECK (length(sha256) = 64),
    text TEXT NOT NULL
) STRICT;

CREATE TABLE extension_proposal (
    id TEXT NOT NULL,
    version INTEGER NOT NULL,
    definition_kind TEXT NOT NULL DEFAULT 'extension' CHECK (definition_kind = 'extension'),
    sentence TEXT NOT NULL,
    evidence TEXT NOT NULL,
    conversation TEXT,
    PRIMARY KEY (id, version),
    FOREIGN KEY (definition_kind, id, version)
        REFERENCES definition_version(target_kind, target_id, version)
) STRICT;

-- What a button sends outside, written before it leaves so the same press never acts twice.
-- 'sent': it left and no answer was recorded.
CREATE TABLE extension_action (
    n INTEGER PRIMARY KEY,
    extension_id TEXT NOT NULL,
    call TEXT NOT NULL,
    what TEXT NOT NULL,
    target TEXT NOT NULL,
    -- Everything that was about to leave, as JSON; emptied on older records.
    content TEXT NOT NULL,
    -- 'sent': it left and no answer was recorded, so nobody knows what came of it.
    state TEXT NOT NULL CHECK (state IN ('sent', 'done', 'error')),
    at INTEGER NOT NULL,
    UNIQUE (extension_id, call)
) STRICT;

CREATE TABLE extension_answer (
    extension_id TEXT NOT NULL,
    call TEXT NOT NULL,
    status INTEGER NOT NULL,
    PRIMARY KEY (extension_id, call)
) STRICT;

-- The owner's "do not ask again": one button, one declared target, one version.
CREATE TABLE extension_waiver (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    extension_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    button TEXT NOT NULL,
    target TEXT NOT NULL,
    declaration TEXT NOT NULL,
    title TEXT NOT NULL,
    label TEXT NOT NULL,
    granted_at INTEGER NOT NULL,
    UNIQUE (extension_id, version, button, target, declaration)
) STRICT;

-- Sent on Telegram at most once: 'sending' is written before the request leaves.
CREATE TABLE extension_message (
    id INTEGER PRIMARY KEY,
    key TEXT NOT NULL UNIQUE,
    extension_id TEXT NOT NULL,
    extension_title TEXT NOT NULL,
    meeting TEXT NOT NULL,
    -- The version whose rendez-vous wrote it: once another serves, it is not sent.
    version INTEGER NOT NULL,
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    occurrences INTEGER NOT NULL DEFAULT 1,
    acknowledged_at INTEGER,
    telegram TEXT NOT NULL DEFAULT 'waiting' CHECK (telegram IN
        ('waiting', 'sending', 'sent', 'failed', 'dropped', 'restored')),
    attempts INTEGER NOT NULL DEFAULT 0,
    sent_at INTEGER
) STRICT;

CREATE UNIQUE INDEX extension_message_unread ON extension_message(extension_id, meeting)
    WHERE acknowledged_at IS NULL;

CREATE TABLE extension_silenced (
    extension_id TEXT PRIMARY KEY NOT NULL
) STRICT;

-- Settings and what the owner keeps

CREATE TABLE setting (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

CREATE TABLE settings_revision (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

CREATE TABLE settings_audit (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    revision INTEGER NOT NULL CHECK (revision > 0),
    key TEXT NOT NULL,
    changed_at INTEGER NOT NULL,
    actor TEXT NOT NULL,
    old_value TEXT,
    new_value TEXT,
    UNIQUE (revision, key)
) STRICT;

CREATE TABLE change_log (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT,
    entity_type TEXT NOT NULL,
    revision INTEGER NOT NULL,
    projection TEXT NOT NULL
) STRICT;

CREATE TABLE kv_entry (
    owner_kind TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    key TEXT NOT NULL,
    size INTEGER NOT NULL CHECK (size >= 0),
    value TEXT NOT NULL,
    PRIMARY KEY (owner_kind, owner_id, key)
) STRICT;

-- The last successful discovery of models: a failed one never replaces it.
CREATE TABLE admin_discovery (
    provider TEXT PRIMARY KEY NOT NULL,
    snapshot TEXT NOT NULL CHECK (json_valid(snapshot))
) STRICT;

-- `recipe` makes a new answer; a failed refresh leaves `answer` and says why.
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

INSERT INTO settings_revision (singleton, revision) VALUES (1, 0);
INSERT INTO retention_pass (singleton) VALUES (1);
INSERT INTO retention_clock (singleton) VALUES (1);
