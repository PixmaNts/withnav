-- Registered migration 20; never edit it, add a new migration instead.
-- A task whose workflow's `task.create` step asked for an automatic start (`start: auto`): the
-- board may start it under the persona's automatic-task rules when it is `todo`, and the
-- approval card said so. A table of its own, as task_external_text: adding a column to task
-- makes SQLite check the table through a statement the migration authorizer refuses.
CREATE TABLE task_auto_start (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES task(id)
) STRICT;
