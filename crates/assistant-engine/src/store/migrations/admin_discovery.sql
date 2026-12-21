-- Registered migration 30; never edit it, add a new migration instead.
-- The last successful model discovery of each provider and its difference with the one before,
-- so a refresh can show new and vanished models; a failed discovery never replaces it, so it
-- cannot mark every model of a provider as vanished.
CREATE TABLE admin_discovery (
    provider TEXT PRIMARY KEY NOT NULL,
    snapshot TEXT NOT NULL CHECK (json_valid(snapshot))
) STRICT;
