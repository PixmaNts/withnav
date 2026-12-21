-- Test fixture only: not registered as a production migration.
CREATE TABLE workflow_pause_control (
    workflow_id TEXT PRIMARY KEY NOT NULL REFERENCES workflow(id),
    paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    admission_watermark INTEGER NOT NULL DEFAULT 0 CHECK (admission_watermark >= 0)
) STRICT;
