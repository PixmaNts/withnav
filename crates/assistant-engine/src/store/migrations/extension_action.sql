-- Registered migration 36; never edit it, add a new migration instead.
-- What a button of an extension sends outside, written before it leaves: a stop of Bosco during
-- the call left no trace, and the same press sent again acted a second time (found in 0.13.0,
-- 2026-12-24). Kept here and not beside the extension's data, whose transaction is open during the
-- call and which the owner can bring back to an earlier day.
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
-- The owner's "do not ask again": one button, one target as it was declared, one version.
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
