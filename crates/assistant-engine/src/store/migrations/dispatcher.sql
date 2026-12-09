-- Unregistered test schema; integration must merge with the task and usage schema.
CREATE TABLE dispatcher_reservation (
    task_id TEXT PRIMARY KEY REFERENCES task(id),
    generation INTEGER NOT NULL CHECK (generation > 0),
    session_id TEXT NOT NULL UNIQUE,
    persona_id TEXT NOT NULL,
    usage_bucket TEXT NOT NULL,
    started INTEGER NOT NULL DEFAULT 0 CHECK (started IN (0,1))
) STRICT;
CREATE TABLE dispatcher_usage (
    persona_id TEXT NOT NULL,
    bucket TEXT NOT NULL,
    deliveries INTEGER NOT NULL CHECK (deliveries >= 0),
    PRIMARY KEY(persona_id, bucket)
) STRICT;
