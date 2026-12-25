-- Registered migration 40; never edit it, add a new migration instead.
-- A task entrusted to an outside agent: the task stays assigned to the persona that entrusted it,
-- this row says to whom it was given. Its presence is what keeps the task from ever being
-- started again, and `agent_id` is what keeps one agent to one running task. A table of its own,
-- as task_auto_start: adding a column to task is refused by the migration authorizer.
CREATE TABLE task_agent (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES task(id),
    agent_id TEXT NOT NULL,
    agent_name TEXT NOT NULL,
    mode_wanted TEXT NOT NULL,
    mode_real TEXT,
    version TEXT
) STRICT;
