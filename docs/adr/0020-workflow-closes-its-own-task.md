# A workflow may close the task it created itself, for its own persona

Date: 2026-12-14

Status: Accepted.

## Context

`may_transition` (`crates/bosco-core/src/kanban.rs`) let `Actor::Workflow` move a task only
from `waiting` to `done` or back to `todo`. The same file lets a workflow create a `todo` task
(`may_create`, `Creator::Workflow`), so the board admitted a state a workflow could not leave.
A test home hit the contradiction: a workflow created a `todo` invoice task and its next step was
refused as `task_transition_refused`, leaving the run failed and the task open.

The need is narrow. A workflow that opens a task to track its own work must be able to close that
task when the work is done. It must not gain the power to close anything else: an owner's task, a
persona's task, or a task another workflow opened. The board's owner, coordinator, dispatcher and
persona rules are not in question, and opening `Waiting -> Done` to the creator case would have
widened a rule that was already correct.

## Decision

- `may_transition` stays the pure, creator-blind matrix. It keeps refusing `todo -> done` for a
  workflow.
- A second function, `may_transition_as(actor, from, to, creator, acting_persona)`, answers
  `may_transition` first and adds exactly one pair: `Actor::Workflow`, `todo -> done`, when the
  stored `creator` is `Creator::Workflow { linked_persona }` and `acting_persona` equals that
  `linked_persona`. Any other combination falls back to the matrix's answer.
- The store's single transition write, `apply_state_update_inner`
  (`crates/bosco-engine/src/store/kanban/mod.rs`), reads the task's `creator_kind` and
  `creator_id` in the `SELECT` it already made inside the transaction, builds the `Creator` from
  them, and passes the workflow's acting persona from the checkpoint's `TaskStepUpdate`. No extra
  query is added.
- A refused transition is unchanged: `UpdateResult::Refused`, mapped to `task_transition_refused`
  for a workflow step, with the task and the run's position untouched.
- No schema change and no migration: the creator columns already exist and already distinguish
  an owner's task from a workflow's.

## Consequences

- A workflow can now finish the lifecycle it started: create a `todo` task, find it, close it.
- A workflow still cannot close a task it did not create, and two workflows linked to different
  personas cannot close each other's tasks. The acting persona must match the creator's linked
  persona exactly.
- Every other actor keeps the matrix answer. The extended test in
  `crates/bosco-core/src/kanban.rs` asserts that no other actor gains `todo -> done`.
- `waiting -> done` for a workflow is unchanged; the earlier rule is why that path already worked.
- Any future actor that needs a creator-aware transition adds its own pair here rather than
  loosening `may_transition`, which stays the single creator-blind description of the board.

## Notes

2026-12-22. A workflow may now also create a task for another persona ([0023](0023-task-steps-composable.md)) and
ask for its automatic start ([0029](0029-automatic-tasks.md)). The close rule is unchanged.

2026-12-29. The actor matrix is gone: nothing but a workflow asked the store which moves it may
make. The rule is one function, `workflow_may_move(from, to, own)`, where `own` means this
workflow created the task for the persona it acts for. What a workflow may do is unchanged.
