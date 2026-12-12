-- Registered migration 16; never edit it, add a new migration instead.
-- The intake of one owner-configured mailbox folder, read-only. Its `source` row holds the
-- processing cursor (the position up to which every message was screened), the health and
-- the last error; this table holds what the reader itself needs across restarts: the floor
-- before which mail is never taken in, the reader's last enumeration baseline (JSON), and the
-- poll bookkeeping.
CREATE TABLE mail_intake (
    source_id TEXT PRIMARY KEY NOT NULL REFERENCES source(id),
    floor INTEGER NOT NULL,
    baseline TEXT,
    last_poll INTEGER,
    failures INTEGER NOT NULL DEFAULT 0 CHECK (failures >= 0)
) STRICT;

-- One message seen in that folder, by the reader's id: its position, its time, a digest of
-- its content (never the content), and where screening left it. The same id read again with
-- another content keeps the first and is counted in `conflicts`.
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
