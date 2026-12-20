-- Registered migration 23; never edit it, add a new migration instead.
-- A task whose creation asked for its result to reach the owner on Telegram (`send_result:
-- telegram`): when the task ends `done` with a text answer, that answer is sent to the owner's
-- private chat. A table of its own, as task_external_text and task_auto_start: adding a column
-- to task makes SQLite check the table through a statement the migration authorizer refuses.
CREATE TABLE task_result_request (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES task(id)
) STRICT;
