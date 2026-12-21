-- Registered migration 27; never edit it, add a new migration instead.
-- Preserve each approved call step's output contract independently of later callee approvals.
CREATE TABLE workflow_call_output_contract (
    workflow_id TEXT NOT NULL,
    version INTEGER NOT NULL,
    step_id TEXT NOT NULL,
    outputs TEXT NOT NULL,
    PRIMARY KEY (workflow_id, version, step_id)
) STRICT;
