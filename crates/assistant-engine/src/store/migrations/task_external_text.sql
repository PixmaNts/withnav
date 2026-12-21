-- Registered migration 13; never edit it, add a new migration instead.
-- A task whose title and description were taken from outside text (an admitted event), whoever
-- created it: the browser and the personas' reads show that text quoted, as data, so an
-- instruction written into an invoice never reads as the owner's or a persona's words. A table
-- of its own, as card_withdrawal: adding a column to task makes SQLite check the table through
-- a statement the migration authorizer refuses.
CREATE TABLE task_external_text (
    task_id TEXT PRIMARY KEY NOT NULL REFERENCES task(id)
) STRICT;
