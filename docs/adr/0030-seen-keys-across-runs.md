# A workflow remembers keys across its runs with a `seen` step

Date: 2026-12-19

Status: Accepted. Related: [0017](0017-assistant-generic-engine.md), [0028](0028-waiting-tasks-across-runs.md),
[0029](0029-automatic-tasks.md). Implemented on `feat/seen-keys`.

## Context

The owner's reference scenario watches offers every morning and asks about the new ones only.
Nothing let a workflow ask « did an earlier run see this key? »: `waiting_for` indexes only waiting
tasks and its index goes when the task closes, `task.find` fails on zero or several matches, and
`find_tasks` is refused in a loop body. A task per seen offer would have flooded the board and still
not given a lookup by an arbitrary key. The drift review of 2026-12-19 asked for a generic, persisted
membership operation with keys the workflow computes, and for an item never to be lost because a
run stopped before evaluating it.

## Decision

- **One step kind, two modes.** `seen` with `check` (exposes `seen`) or `add` (exposes `added`). The
  key is an N0 text the workflow computes (an offer's url); the engine knows nothing of offers.
- **Per workflow.** Keys belong to the workflow id, survive new versions and are never visible to
  another workflow: the simplest isolation, and one workflow's memory cannot steer another's.
- **The answer comes from the commit.** The membership read or insert runs inside the step's
  checkpoint transaction after the run's fence, and that value is stored as the step's result and
  returned to the driver. A resumed run reads it instead of asking again; two runs adding the same
  key get exactly one `added: true`.
- **Add after the work.** The documented pattern checks first and adds only once the evaluation (a
  decision, a question to the owner, a task) is done: a run that stops before `add` leaves the item
  unseen, so it comes back the next time rather than being lost. Its earlier work may then repeat;
  workflows that may overlap use `queued`. Adding first and gating on `added` stays possible when
  the owner prefers never repeating to never missing.
- **Bounded.** A set keeps its newest 10 000 keys (insertion order, oldest dropped in the same
  transaction): a very old item may come back, a forgotten workflow cannot grow without bound. No
  expiry by time. The workflow's detail shows each set's count and last key; an owner control to
  empty a set is deferred.
- **A search answering JSON in its text counts as structured.** The owner's search server answers
  its results as JSON inside one text block. The direct call used by a `tool` step reads such a
  block as the structured reply (redacted and bounded like `structuredContent`, never when real
  `structuredContent` was sent), so a real search can feed a loop without an adapter. Persona
  sessions' tool results are unchanged.

## Consequences

- A cron workflow can search, skip what it already saw, ask Jev or the owner about the rest and
  create tasks, across restarts, without duplicating questions for offers already handled.
- Rejected: a store per persona (two workflows would share and steer each other's memory), a
  general query language over runs, time-based expiry (no need yet), retroactive cleanup when a
  workflow's definition changes its key.

## Notes

2026-12-22. A loop body accepts `seen` steps and no `find_tasks`. The owner's control to empty a set is still not built.
