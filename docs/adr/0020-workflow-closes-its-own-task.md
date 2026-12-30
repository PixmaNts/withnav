# A workflow may close the task it created itself, for its own persona

Date: 2026-12-14

Status: Accepted.

## Context

A workflow could create a `todo` task but only move a task that was `waiting`, so the board
admitted a state a workflow could not leave. A test home hit the contradiction: a workflow created
a `todo` invoice task and its next step was refused as `task_transition_refused`, leaving the run
failed and the task open.

The need is narrow. A workflow that opens a task to track its own work must be able to close that
task when the work is done. It must not gain the power to close anything else: an owner's task, a
persona's task, or a task another workflow opened.

## Decision

- `workflow_may_move(from, to, own)` (`crates/bosco-core/src/kanban.rs`) is the whole rule: a
  workflow moves `waiting` to `done` or `todo`, and `todo` to `done` only when `own`.
- `own` means the task's stored creator is a workflow acting for the persona the running workflow
  acts for. The store reads it in the transaction that writes the move
  (`store/kanban/mod.rs`, `move_task_for_workflow`).
- A refused move leaves the task and the run's position untouched, and the step fails as
  `task_transition_refused`.

## Consequences

- A workflow can finish the lifecycle it started: create a `todo` task, find it, close it.
- A workflow still cannot close a task it did not create, and two workflows linked to different
  personas cannot close each other's tasks.

## Notes

2026-12-22. A workflow may now also create a task for another persona ([0023](0023-task-steps-composable.md)) and
ask for its automatic start ([0029](0029-automatic-tasks.md)). The close rule is unchanged.
