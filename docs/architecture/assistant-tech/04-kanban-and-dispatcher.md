# Technical specification 4: kanban and dispatcher

Status: **Proposed**, 2026-12-03. Product specification: [assistant-engine.md](../assistant-engine.md)
(sections 5.2, 6.1, 6.2). Storage: [zoom 2](02-data-and-storage.md) (`task`, `usage`). Settled with
the owner in the technical grill of 2026-12-03.

## 1. A task

| Field | Meaning |
| --- | --- |
| title, description | what the task is about, readable by the owner |
| type | `task`, `suggestion` (expires silently) or `incident` (for the coordinator) |
| state | to do, running, waiting, blocked, done, failure, cancelled (product spec 6.1) |
| assignee | a persona, or the owner |
| creator | the owner, a persona, a workflow run, the watchdog |
| parent | the task this one was split from, if any |
| due date | optional deadline; creates a reminder (section 6) |
| expiry | suggestions only |
| data, result | JSON |
| evidence | references to mails, runs, outputs |
| **waiting for** | for a waiting task: what it waits for, as search keys, e.g. `{"supplier": "EDF", "reference": "F-123"}` |
| block reason | for a blocked task: an unanswered card, another task, "interrupted" |
| lock | owner session, generation, expiry (section 4) |

## 2. Finding waiting tasks

The "waiting for" keys are indexed. A workflow node **"find tasks"** filters waiting tasks with an
N0 condition, e.g. `waiting_for.reference == receipt.reference`, and returns none, one or several.
Several matches with no precise identifier: the workflow asks the owner (product spec 4.4).

```mermaid
sequenceDiagram
    participant R as Workflow Receipt
    participant K as Kanban
    participant O as Owner

    R->>K: find tasks: state waiting, type invoice, condition on waiting_for
    alt one match
        K-->>R: task
        R->>K: record receipt, state done
    else several matches
        K-->>R: tasks
        R->>O: card: which invoice does this receipt pay?
    else none
        K-->>R: nothing
        R->>K: task for the owner: receipt without invoice (evidence attached)
    end
```

## 3. The dispatcher

Deterministic code, not a model (product spec 5.1).

- **Wake-up**: every kanban change notifies it in memory right after its commit. A **sweep every 30
  seconds** catches a lost notification and finds expired locks.
- **Delivery** of a task in "to do" assigned to a persona:
  1. the persona is enabled, under its budget (section 5) and under its concurrency limits;
  2. the persona still holds the rights the task needs;
  3. in one transaction: state → running, lock taken, delivery counted in `usage`;
  4. a new persona session starts with the task.
- Tasks assigned to the owner are not delivered (section 6). A task without an assignee, or whose
  assignee lacks the rights, is reassigned to the coordinator.
- **Concurrency**: at most **2 task sessions per persona** and **4 agent sessions in total**, both
  configurable. The owner's conversation with a persona in its topic is not counted: the owner never
  waits behind a task.

```mermaid
flowchart TD
    change["Kanban change (commit)"] --> notify["Notify dispatcher"]
    sweep["Sweep every 30 s"] --> scan
    notify --> scan["Find deliverable tasks<br/>(to do, assigned to a persona)"]
    scan --> en{"Persona enabled<br/>and under budget?"}
    en -- no --> wait["Stays to do"]
    en -- yes --> cap{"Under 2 per persona<br/>and 4 in total?"}
    cap -- no --> wait
    cap -- yes --> rights{"Assignee holds<br/>the rights?"}
    rights -- no --> coord["Reassigned to coordinator"]
    rights -- yes --> deliver["One transaction: running,<br/>lock, usage counted"]
    deliver --> session["New persona session"]
    sweep --> expired{"Expired lock?"}
    expired -- yes --> blocked["Blocked: interrupted<br/>+ incident for coordinator"]
```

## 4. Locks

- Taken at delivery: **2 minutes**, renewed every **30 seconds** by the working session. Each
  delivery bumps a **generation**; a session holding an older generation cannot write the task any
  more.
- Expiry (session crashed or hung): the task becomes **blocked: interrupted** — not "to do" again,
  because it may already have produced effects — and an incident task wakes the coordinator. An
  interrupted agent that had produced no effect yet is restarted automatically in a new session
  instead (product spec 4.5).

## 5. Budgets

- Each model call made by a persona's session, or by a workflow linked to that persona, records its
  cost: tokens × the price table in settings. Usage is counted per persona, per day (reset at
  midnight in the configured time zone) and per hour (delivered tasks).
- Limits per persona, in settings: daily cost, tasks per hour.
- Over a limit: the persona is **paused**, its tasks stay "to do", running sessions finish their
  current task, and the coordinator tells the owner **once**. The owner resumes the persona (or the
  next day resets the daily cost).

## 6. The owner's tasks

The dispatcher delivers nothing to the owner. Tasks assigned to the owner appear in the web app's
kanban and in the morning digest. A task with a due date creates a **scheduled reminder**, sent on
Telegram in the topic of the persona that created the task (General for the owner's own tasks).
One reminder, no follow-ups (no nagging).

## 7. Checks

| Contract | Proof |
| --- | --- |
| Only the dispatcher moves a task from to do to running | transition rights test per actor (product spec 6.1 table) |
| A task is delivered once, even with a lost notification or two sweeps racing | duplicate notifications and concurrent sweeps |
| A session with an old lock generation cannot write the task | lock taken over, then late write |
| An expired lock blocks the task and creates one incident | kill the session, wait for expiry |
| Concurrency limits hold (2 per persona, 4 in total) and topic conversations are not counted | 10 tasks for one persona, owner talking meanwhile |
| A persona over budget is paused, told once, its tasks stay to do | fake price table, costly fake model |
| A task whose assignee lost its rights goes to the coordinator | revoke between creation and delivery |
| "Find tasks" returns none / one / several and the workflow asks on several | waiting tasks with overlapping keys |
| A due date produces exactly one reminder in the right topic | task with due date, clock advanced |
