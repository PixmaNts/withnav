-- Registered migration 37; never edit it, add a new migration instead.
-- The requests of extensions that were answered by a redirection, which Bosco never follows: said
-- as done, one of them would claim an effect nobody saw. Beside extension_action, whose states are
-- checked and fixed.
CREATE TABLE extension_redirect (
    extension_id TEXT NOT NULL,
    call TEXT NOT NULL,
    PRIMARY KEY (extension_id, call)
) STRICT;
