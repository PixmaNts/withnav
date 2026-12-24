-- Registered migration 37; never edit it, add a new migration instead.
-- What a rendez-vous of an extension tells the owner: read on the page like a reminder, and sent
-- on Telegram at most once. `key` names it in the extension's own file, so handing it over twice
-- after a stop writes one row. `telegram` is what became of the send: written 'sending' before the
-- request leaves, so a stop in between never sends it a second time.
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
-- One unread message per rendez-vous: a later one takes its place.
CREATE UNIQUE INDEX extension_message_unread ON extension_message(extension_id, meeting)
    WHERE acknowledged_at IS NULL;

-- The extensions the owner silenced. Kept beside their versions and data: a new version and a
-- return of data leave it.
CREATE TABLE extension_silenced (
    extension_id TEXT PRIMARY KEY NOT NULL
) STRICT;
