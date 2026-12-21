---
name: workflow-tasks
description: Load before writing a workflow step or subscription that finds, closes or waits for a task — task find and update, waiting_for, find_tasks, and the kanban.owner_done@1 trigger.
---

# Workflow tasks

## Close the task a receipt answers

A `find` step names one task, an `update` step moves it. Together they close a task the workflow
did not create itself, from an event that arrives later. « Une facture reçue clôt la tâche de
rapprochement qui l'attendait »:

```json
{
  "lang": 1,
  "kind": "workflow",
  "id": "cloture-facture",
  "persona": "budget",
  "mode": "parallel",
  "sensitivity": "private",
  "inputs": [],
  "subscribe": [{"event": "demo.invoice@1"}],
  "limits": {"allowance_s": 60},
  "outputs": {"closed": {"type": "boolean"}},
  "steps": [
    {"id": "waiting", "task": {"find": {"category": "'rapprochement'", "state": "'waiting'"}}},
    {"id": "close", "task": {"update": "waiting.task_id", "state": "'done'", "revision": "waiting.revision", "result": "event.payload.subject"}},
    {"id": "mark_closed", "output": {"closed": "True"}}
  ]
}
```

`find` matches `state`, `assignee` and `category` as exactly written, on ordinary tasks only.
`waiting.task_id` is the one task it found and `waiting.revision` the revision it read: `waiting`
names the `find` step, and its result holds `task_id` and `revision` (and, for an `update`, the
`state` it asked for). Pass `revision` to `update`; `result` records a short line on the task.

Tell the owner what happens when the lookup is not one task. No match fails the run as
`task_not_found`; two or more fail it as `task_ambiguous` and list the candidates, so nothing is
guessed and no second task is made. The transition rules are the board's: a workflow may close a
`waiting` task or send it back to `todo`, close a `todo` task **a workflow of its own persona created**
(itself or another), and any other move fails as `task_transition_refused` with the task
unchanged: a `todo` task the owner or another persona's workflow created stays out of reach. The failing step writes
nothing; what earlier steps committed stays.

## Wait for earlier tasks

A `create` step may name 1 to 8 predecessor tasks with `after`. The task is not started by the
board and cannot be launched by hand until every named task is `done`; a predecessor that failed
or was cancelled keeps it held, with nothing cascading automatically.

```json
{
  "steps": [
    {"id": "prepare", "task": {"create": {
      "assignee": "persona:budget", "title": "'Préparer les comptes'", "category": "comptes", "data": {}
    }}},
    {"id": "publish", "task": {"create": {
      "assignee": "persona:budget", "title": "'Publier les comptes'", "category": "comptes", "data": {},
      "after": ["prepare.task_id"]
    }}}
  ]
}
```

Each entry of `after` is an N0 expression giving one task id: a quoted literal id such as
`"'task-123'"` or an earlier step's result path such as `"prepare.task_id"`. Every id must name
an existing ordinary task, none may be the new task itself, and the list may not form a cycle;
those checks run when the task is created. The validator refuses 0 or more than 8 entries
(`task_after_count`), a repeated entry (`task_after_duplicate`) and a non-text expression
(`task_after_type`); an evaluated value that is empty or not a usable id fails the run as
`task_after_invalid` and creates nothing. The owner can remove a dependency in the task's edit
form; there is no automatic cascade when a predecessor fails or is cancelled.

## Open a wait in one run, close it in another

One workflow opens a task in state `waiting` with `waiting_for`; another run finds it by those
exact pairs and closes it. Both match on `event.payload.reference`: it is the owner's short
reference for what is awaited (for example `F-2026-118`), which the closing note repeats; `text`
only says what happened.

```json
{
  "lang": 1, "kind": "workflow", "id": "ouvre-attente", "persona": "coordinator",
  "mode": "parallel", "sensitivity": "private", "inputs": [],
  "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60}, "outputs": {},
  "steps": [{"id": "wait", "task": {"create": {
    "assignee": "owner", "title": "event.payload.text", "category": "attentes",
    "data": {"reference": "event.payload.reference"},
    "waiting_for": {"reference": "event.payload.reference"}
  }}}]
}
```

```json
{
  "lang": 1, "kind": "workflow", "id": "cloture-attente", "persona": "coordinator",
  "mode": "parallel", "sensitivity": "private", "inputs": [],
  "subscribe": [{"event": "owner.note@1"}], "limits": {"allowance_s": 60},
  "outputs": {"resultat": {"type": "string"}},
  "steps": [{"id": "match", "find_tasks": {
    "category": "'attentes'", "waiting_for": {"reference": "event.payload.reference"},
    "none": [{"id": "none_out", "output": {"resultat": "'aucune tâche en attente'"}}],
    "one": [
      {"id": "close", "task": {"update": "match.task_id", "state": "'done'", "revision": "match.revision", "result": "'réglée'"}},
      {"id": "one_out", "output": {"resultat": "'tâche close'"}}
    ],
    "several": [{"id": "choose", "ask": {
      "context": "event.payload.reference", "options": ["attendre", "ignorer"],
      "on_answer": {
        "attendre": [{"id": "kept", "output": {"resultat": "'plusieurs tâches : attente conservée'"}}],
        "ignorer": [{"id": "ignored", "output": {"resultat": "'plusieurs tâches : ignoré'"}}]
      },
      "on_refused": [{"id": "refused", "output": {"resultat": "'plusieurs tâches : refusé'"}}]
    }}]
  }}]
}
```

`find_tasks` takes the criteria of `task.find` and never fails on the count: zero tasks runs
`none`, exactly one runs `one`, several run `several`. The three blocks are required, may be
empty, and each rejoins the next step. Inside `one` only, the step's id exposes `task_id` and
`revision`; reading them in `none`, `several` or after the step is refused. `find_tasks` never chooses between several
tasks: put an `ask` in `several`; the answer routes the run and closes nothing by itself.
`task.find` stays the short form for "exactly one or fail". A loop body cannot hold `find_tasks`.
The owner can end any wait by hand on the board (done, cancelled, or back to do).

## Wait for the owner to finish a task

Read the ordinary `todo` task with `tasks_read`. If several tasks match, ask the owner which
one. Use the returned id and current revision, not the revision it will have after completion.
For example, replace both values in this single subscription:
`"subscribe":[{"event":"kanban.owner_done@1","task_id":"example","revision":2}]`.

Explain the one-time trigger before proposing. Only the owner moving this task from `todo` to
`done` fires it, either by marking it done or moving it on the board. Any intervening edit
invalidates the binding. Reopening does not rearm it. If the workflow is disabled or its persona
paused at completion, that opportunity is lost. There is no separate cancellation control.

The trigger confers no task-reading rights. Use `now` for the transition time. There is no
`event.payload`; keep task contents out of the definition. A `task` step is allowed with
literals, `now` or earlier step results; reading `event` is refused because the trigger carries
no payload schema. Check `owner_done` with `workflows_read` and the result with `runs_read`.

