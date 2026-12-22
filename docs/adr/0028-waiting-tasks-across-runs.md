# Waiting tasks carry named text pairs and routed finds close them across runs

Date: 2026-12-19

Status: Accepted. Specification: [assistant-engine.md](../architecture/assistant-engine.md) §4.4;
[04-kanban-and-dispatcher.md](../architecture/assistant-tech/04-kanban-and-dispatcher.md) §2;
[03-definitions.md](../architecture/assistant-tech/03-definitions.md) §2. Related:
[0023](0023-task-steps-composable.md), [0025](0025-ask-card.md). Implemented on
`feat/waiting-tasks`.

## Context

A workflow that waits for an outside event cannot stay alive until the event arrives. The kanban
already has a `waiting` state, a `waiting_for` JSON column, a `waiting_task_key` index, and a
create rule letting a workflow create a waiting task; the task step could only create `todo`
tasks, and `find` only matched state, assignee and category. The definition format also reserved
a `find_tasks` step with `none`, `one` and `several` blocks that had no executor, plus an N0
`where` condition over tasks; a separate indexed lookup with an N0 predicate existed in the store
with test callers only.

## Decision

- **A structured wait is named text pairs.** `task.create` accepts an optional `waiting_for`
  object of 1 to 8 named N0 text expressions (keys `^[a-z][a-z0-9_]{0,39}$`, the key `kind`
  refused because the owner's manual wait uses `{"kind":"owner","reason":...}`). With it the task
  is created in state `waiting` with the evaluated pairs stored in `task.waiting_for` and indexed
  in `waiting_task_key` in the same transaction; without it nothing changes. A value empty after
  trimming or longer than 200 characters fails the run as `task_waiting_for_invalid` and creates
  nothing.
- **Find matches exact pairs through the index.** `task.find` accepts the same `waiting_for`
  object and selects ordinary tasks in state `waiting` whose index holds every named pair with
  exactly that value, combined with `category` and `assignee`; a task waiting on more keys still
  matches, and `state` with `waiting_for` is refused unless it is the literal `'waiting'`. The
  pair predicates are bound SQL parameters and apply before the find limit. N0 matching over
  tasks (the reserved `where` condition) is not offered yet.
- **`find_tasks` is the routed find.** The reserved step kind takes the same criteria and three
  required blocks, `none`, `one` and `several`, which may be empty and rejoin the next sibling
  step when they end. It never fails on the count and never chooses between several tasks: zero
  tasks run `none`, exactly one runs `one`, more run `several`, and a definition puts an `ask`
  step in `several` for the owner. Its committed result is `{"outcome": ...}`, with `task_id` and
  `revision` on `one`; `<id>.task_id` and `<id>.revision` are exposed inside `one` only, and a
  resumed run binds them only when the committed outcome is `one`. `task.find` remains the short
  form for "exactly one or fail". A loop body still accepts only `task` steps, so `find_tasks`
  is refused there.
- **Closing is a compare-and-set.** A later run finds the waiting task and moves it to `done`
  with the existing `task.update` and the revision it read. The transition deletes the index rows
  in the same transaction; the `waiting_for` JSON column stays populated. A stale revision stays
  a named failure (`task_revision_changed`) with nothing written rather than a question to the
  owner; routing on update is not offered. The task list and detail expose a workflow wait as
  `waiting_pairs` only while the task is in state `waiting`, leaving `wait_reason` for manual
  waits.
- **Unused scaffolding is removed.** The reserve-only `find_waiting` indexed N0 lookup,
  `Matches` and `ValidatedMatch` are deleted; every find goes through `find_task_ids`.

## Consequences

- A wait opened by one run and its closing event days later work across processes and restarts;
  two waiting tasks with the same pair are refused as `task_ambiguous` unless a definition routes
  them, and two receipt runs cannot close the same task twice (the second update fails as
  `task_revision_changed`).
- No schema change or migration was needed: the `waiting_for` column and `waiting_task_key`
  table already existed. The owner's manual wait display is unchanged; the workflow wait shows
  its pairs in French on the board and in the task detail, and the approval card, graph and
  Coordinator authoring skill describe the criteria, routes and waiting keys.
- Not offered yet: choosing one of several candidates from the owner's answer card (the answer
  routes the run and closes nothing by itself), an N0 condition over tasks, a route on
  `task.update`, and `find_tasks` inside a loop body.

## Notes

2026-12-22. A loop body now accepts seven kinds of steps: `task`, `if`, `transform`, `decide`, `ask`, `seen` and
`tool`. `find_tasks` is still refused there.
