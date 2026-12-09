-- Unregistered schema: migration numbering and cross-domain assembly belong to integration.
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
