-- Registered migration 37; never edit it, add a new migration instead.
-- The HTTP status an address answered a request of an extension with: « accepted » is not « done »,
-- and a redirection, which Bosco never follows, is neither. Beside extension_action, whose states
-- are checked and fixed.
CREATE TABLE extension_answer (
    extension_id TEXT NOT NULL,
    call TEXT NOT NULL,
    status INTEGER NOT NULL,
    PRIMARY KEY (extension_id, call)
) STRICT;
