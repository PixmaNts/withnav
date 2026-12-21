-- One optional row per workflow whose new webhook admissions and claims an owner pause
-- controls. No row keeps the workflow's earlier behavior. `revision` orders pause and resume
-- writes; `admission_watermark` counts admissions made while paused, so a resume preview read
-- before one of them is detectably stale.
CREATE TABLE workflow_pause_control (
    workflow_id TEXT PRIMARY KEY NOT NULL REFERENCES workflow(id),
    paused INTEGER NOT NULL DEFAULT 0 CHECK (paused IN (0, 1)),
    revision INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    admission_watermark INTEGER NOT NULL DEFAULT 0 CHECK (admission_watermark >= 0)
) STRICT;
