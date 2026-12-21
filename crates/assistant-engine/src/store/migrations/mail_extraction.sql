-- Registered migration 18; never edit it, add a new migration instead.
-- What extraction made of a clean mail message: an invoice, admitted as one `mail.invoice@1`
-- event (its admission id), or explicitly not an invoice (no event). Written in the same
-- transaction as the event and its runs; a message with a row here is finished, and the
-- processing cursor may move past it. No mail content is kept.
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
