-- Unregistered schema: migration numbering and cross-domain assembly belong to integration.
-- Authorization requests. A card is about a structural change or about one step iteration of a
-- run, is answered at most once, and its approval is applied at most once.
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

CREATE UNIQUE INDEX card_pending_step ON card(run_id, node_id, iteration)
    WHERE state = 'pending' AND run_id IS NOT NULL;
CREATE INDEX card_pending_by_expiry ON card(expires_at) WHERE state = 'pending';
