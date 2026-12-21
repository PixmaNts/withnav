-- Timestamps are UTC Unix milliseconds. Polymorphic owner identities require
-- store validation; SQLite cannot reference different parent tables by kind.
-- definition_change and grant_right represent changes and grants respectively.
CREATE TABLE definition_version (
    target_kind TEXT NOT NULL CHECK (target_kind IN ('workflow', 'persona', 'input', 'event_kind', 'extension')),
    target_id TEXT NOT NULL,
    version INTEGER NOT NULL CHECK (version > 0),
    content_hash TEXT NOT NULL CHECK (length(content_hash) > 0),
    definition TEXT NOT NULL,
    PRIMARY KEY (target_kind, target_id, version)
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

CREATE TABLE persona (
    id TEXT PRIMARY KEY NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('enabled', 'paused')),
    definition_kind TEXT NOT NULL DEFAULT 'persona' CHECK (definition_kind = 'persona'),
    active_version INTEGER,
    FOREIGN KEY (definition_kind, id, active_version)
        REFERENCES definition_version(target_kind, target_id, version)
) STRICT;

CREATE TABLE definition_change (
    id TEXT PRIMARY KEY NOT NULL,
    target_kind TEXT NOT NULL CHECK (target_kind IN ('workflow', 'persona', 'input', 'event_kind', 'extension')),
    target_id TEXT NOT NULL,
    base_version INTEGER,
    proposed_hash TEXT NOT NULL CHECK (length(proposed_hash) > 0),
    proposed_definition TEXT NOT NULL,
    FOREIGN KEY (target_kind, target_id, base_version)
        REFERENCES definition_version(target_kind, target_id, version)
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

CREATE INDEX grant_by_holder ON grant_right(holder_kind, holder_id, target_kind, target_id, right_name);
CREATE INDEX grant_by_expiry ON grant_right(expires_at) WHERE expires_at IS NOT NULL;

CREATE TABLE kv_entry (
    owner_kind TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    key TEXT NOT NULL,
    size INTEGER NOT NULL CHECK (size >= 0),
    value TEXT NOT NULL,
    PRIMARY KEY (owner_kind, owner_id, key)
) STRICT;

CREATE TABLE setting (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL,
    revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;

CREATE TABLE settings_revision (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    revision INTEGER NOT NULL CHECK (revision >= 0)
) STRICT;
INSERT INTO settings_revision (singleton, revision) VALUES (1, 0);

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
