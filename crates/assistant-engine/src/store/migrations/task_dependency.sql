-- Registered migration 24; never edit it, add a new migration instead.
-- A task waiting for earlier tasks: `task_id` is held until each `depends_on` task is `done`.
-- A table of its own, as task_external_text and task_auto_start: adding a column to task makes
-- SQLite check the table through a statement the migration authorizer refuses.
CREATE TABLE task_dependency (
    task_id TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    depends_on TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    PRIMARY KEY (task_id, depends_on),
    CHECK (task_id <> depends_on)
) STRICT;
CREATE INDEX task_dependency_depends_on ON task_dependency(depends_on, task_id);
