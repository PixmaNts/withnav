-- Registered migration 17; never edit it, add a new migration instead.
-- Where screening left a recorded message: when it was screened, the safe reason a message was
-- set aside (a fixed text of the filter's, never mail content), an opaque reference the owner's
-- review names it by, and when the owner dismissed it. A message that passed stays `passed` in
-- mail_intake_message until extraction takes it: the processing cursor never moves past it.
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
