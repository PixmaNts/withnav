-- Unregistered index for equality lookup of one declared waiting key.
CREATE TABLE waiting_task_key (
    task_id TEXT NOT NULL REFERENCES task(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (task_id, key)
) STRICT;
CREATE INDEX waiting_task_key_lookup ON waiting_task_key(key, value, task_id);
