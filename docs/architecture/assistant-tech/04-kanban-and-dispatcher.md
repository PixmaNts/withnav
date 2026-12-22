# Technical specification 4: kanban and dispatcher

Status: **in service in another form**. Written 2026-12-03 as a design; checked against the code of
release 0.11.0 on 2026-12-22. [ADR 0028](../../adr/0028-waiting-tasks-across-runs.md) (waiting tasks) and
[ADR 0029](../../adr/0029-automatic-tasks.md) (automatic tasks) are the references. Sections 1 and 2 are
close to the code; sections 3 to 5 are not. Product specification: [assistant-engine.md](../assistant-engine.md) (sections
4.4, 4.5, 5.2, 6.1, 6.2). Storage: [zoom 2](02-data-and-storage.md) (`task`, `usage`).

**As built, in short.**

- A task assigned to a persona starts when the owner asks (« Lancer »), or by itself when the persona's
  « Tâches automatiques » switch is on and the task may start alone.
- Limits: automatic tasks at a time per persona (1 by default) and in total (4), and starts per hour (6).
- The turn's end closes the task: `done`, `blocked`, `failure` or `cancelled`. There is no `finish` tool.
- The lock lasts longer than the turn may, and is never renewed. A lost turn fails the task; nothing is
  started again by itself.
- A task may wait for up to 8 earlier tasks. This came later than this design.
- Incidents are recorded and told to the owner. Waking the Coordinator with them is planned.
- Suggestions of personas are planned. Costs and budgets are postponed (owner, 2026-12-21).

## 1. A task

**As built.** The fields exist, except the N0 use of « waiting for » (section 2). `required rights` is always
empty today. A workflow does not fill the due date.

| Field | Meaning |
| --- | --- |
| title, description | what the task is about, readable by the owner |
| type | `task`, `suggestion` (expires silently) or `incident` (for the coordinator) |
| category | free domain label set by the creator (e.g. `invoice`, `appointment`), used for search and display |
| state | to do, running, waiting, blocked, done, failure, cancelled (product spec 6.1) |
| assignee | a persona, **the owner**, or **unassigned** (distinct values) |
| creator | derived from the caller by the engine (owner, persona, run, watchdog), never from task data |
| parent | the task this one was split from, if any |
| required rights | the workflows or tools the task expects its assignee to hold |
| due date | optional deadline; creates a reminder (section 6) |
| expiry | suggestions only |
| data, result | JSON; **data from outside sources keeps its source label** (e.g. "mail"), so a persona reading it treats it as an observation, never as an owner instruction |
| evidence | references to mails, runs, outputs |
| waiting for | for a waiting task: search keys, e.g. `{"supplier": "EDF", "reference": "F-123"}` |
| block reason / wake reason | why it is blocked; why it went back to "to do" (a result arrived, a block cleared) |
| lock | owner session, generation, expiry (section 4) |
| revision | bumped on every change; updates are compare-and-set on it |

### 1.1 Who may create a task for whom

| Creator | May assign to | Initial state |
| --- | --- | --- |
| Owner | anyone | to do |
| Persona | another persona, itself, the owner, the coordinator | to do |
| Workflow run | its linked persona, the owner, unassigned | to do or waiting |
| Watchdog, effect recovery | the coordinator (incidents) | to do |

A persona may assign a task to a persona that holds rights it lacks (asking Budget to pay is
legitimate); the assignee acts with **its own** rights and its own judgement, and the dispatcher
checks the assignee's rights, not the creator's.

## 2. Finding waiting tasks

The "waiting for" keys are indexed. A workflow node **"find tasks"** filters waiting tasks by
category and an N0 condition, e.g. `category == 'invoice' and waiting_for.reference ==
fields.reference`, and returns none, one or several. Several matches with no precise identifier:
the workflow asks the owner (product spec 4.4). Updating a found task is a **compare-and-set on
its revision**: if two receipt runs found the same invoice, the second update fails and that run
asks the owner instead of closing the task twice.

> Implemented today: workflows find waiting tasks with `task.find` or routed `find_tasks` by exact
> `category`, `assignee`, `state` and `waiting_for` pairs through the index; the N0 condition is
> not offered yet, and a revision conflict stays a named failure (`task_revision_changed`) with
> nothing written. See [ADR 0028](../../adr/0028-waiting-tasks-across-runs.md).

```mermaid
sequenceDiagram
    participant R as Workflow Receipt
    participant K as Kanban
    participant O as Owner

    R->>K: find tasks: waiting, category invoice, condition on waiting_for
    alt one match
        K-->>R: task (revision 7)
        R->>K: update if revision is still 7: receipt recorded, done
    else several matches, or revision changed
        K-->>R: tasks
        R->>O: card: which invoice does this receipt pay?
    else none
        K-->>R: nothing
        R->>K: task for the owner: receipt without invoice (evidence attached)
    end
```

## 3. The dispatcher

**Historical**, 2026-12-03, replaced by [ADR 0029](../../adr/0029-automatic-tasks.md). Still true: it is
deterministic code, one transaction checks and claims, and a loop woken by board changes looks again every
30 seconds. Not true: reservations, automatic redelivery, two sessions per persona, a slot kept for
incidents, reassignment to the Coordinator.

Deterministic code, not a model (product spec 5.1). **It is the only actor that moves a task to
running.** Anyone else who wants a persona to work on a task (a background result arrived, a block
cleared, the owner relaunches a failure) moves it to **to do** with a **wake reason**.

- **Wake-up**: every kanban change notifies it in memory after its commit; a **sweep every 30
  seconds** catches a lost notification, expired locks, expired suggestions and due reminders.
- **Delivery**, in **one writer transaction**: recheck that the task is still "to do" and
  assigned to an enabled persona under budget and under the concurrency limits; recheck its
  required rights; set running, take the lock (new generation), reserve a session id, count the
  delivery in `usage`. The session is started **after** the commit, keyed by (task, generation).
- **Reservation recovery**: persist the charge's original usage bucket with the reservation. Before
  any session work, the host marks that generation started under its live fence. If startup or
  expiry finds a reservation still unstarted, atomically release it, reverse its charge in that
  bucket exactly once and return the task to "to do" without using a redelivery attempt. A started
  generation retains its charge; any later actual delivery is a new attempt.
- **Startup**: sessions do not survive a process restart, so at startup every running task is
  settled at once (no waiting for lock expiry): release unstarted reservations as above; started
  sessions with no effect produced or in doubt go back to "to do"; others become
  `blocked: interrupted`, summarized in **one** task incident.
- Tasks assigned to the owner are never delivered (section 6). Unassigned tasks, or tasks whose
  assignee lacks the rights, are reassigned to the coordinator.
- **Concurrency**: at most **2 task sessions per persona** and **4 in total**, configurable; one
  extra slot is reserved for the coordinator's incident tasks. The owner's conversations with
  personas are not counted.

```mermaid
flowchart TD
    change["Kanban change (commit)"] --> scan
    sweep["Sweep every 30 s"] --> scan["Find tasks in 'to do'<br/>assigned to a persona"]
    scan --> tx["One transaction: still to do? persona enabled,<br/>under budget and limits? rights held?"]
    tx -- no rights --> coord["Reassigned to coordinator"]
    tx -- "not now" --> wait["Stays to do"]
    tx -- ok --> deliver["running, lock gen+1,<br/>session id reserved, usage counted"]
    deliver --> session["Mark generation started under live fence<br/>before session work"]
    sweep --> expired{"Lock expired?"}
    expired -- "unstarted reservation" --> release["Back to 'to do'<br/>reverse charge once"]
    expired -- "started, no produced effect AND no effect in doubt" --> redo["Back to 'to do'<br/>(at most 2 times)"]
    expired -- "started, effect produced or still in doubt" --> blocked["Blocked: interrupted<br/>one task incident per (task, generation)"]
```

## 4. Sessions, locks and finishing

**Historical**, 2026-12-03, replaced by [ADR 0029](../../adr/0029-automatic-tasks.md). Still true: a session whose
lock was lost cannot start another tool call. A turn is limited to 10 minutes.

- **Lock**: 2 minutes, renewed every 30 seconds **by the host loop around the session** (a session
  has no timer of its own). A task has a **maximum working duration** (e.g. 30 minutes), after which
  renewal stops even if the model call hangs. Time parked on a synchronous workflow's card is
  not active task work; the host renews the fenced lock while that task session waits. Exact
  active-time accounting and watchdog integration still need verification.
- **Fencing**: the lock generation is checked inside every write of the session, **including commit
  1 of every effect** (zoom 1). A session whose lock expired, or whose task was cancelled, can
  neither renew nor start an effect, even before another delivery happens; it is closed.
- **Finishing**: a persona ends its work through a **`finish` tool**: final state (done, failure,
  waiting with its keys, blocked with its reason), result and evidence. One transaction records
  them and releases the lock and the slot. A turn that ends without calling `finish` gets one
  reminder in the same session, then the task becomes `blocked: no outcome`.
- **Harness permission questions** return tool errors without opening a card. An engine workflow
  card instead parks the pending [synchronous call](01-execution-core.md#7-calls-between-personas-and-workflows)
  until the workflow returns.
- **Lock expiry after start**: if the session had produced no effect and none remains in doubt, the task goes back to "to do" and is
  redelivered (at most twice); otherwise it becomes `blocked: interrupted` and **one** incident,
  unique per (task, generation), wakes the coordinator. If an incident task itself cannot be
  handled, the owner is notified directly by code (section 5.3).
  This task-interruption policy is separate from the [effect-recovery incident](01-execution-core.md#62-doubt-at-restart),
  which requires an unresolved outcome.

## 5. Budgets

**Not built, postponed** (owner, 2026-12-21): the model gateway handles budgets. Only the counts of automatic
tasks exist. Pausing a persona is in service, by the owner's hand
([ADR 0036](../../adr/0036-persona-lifecycle.md)).

### 5.1 Counting

Each model call — from a persona's task session, its sub-agents, or a workflow linked to that
persona (decision, LLM call, agent nodes) — records its cost: tokens × the price table in settings.
**A model missing from the price table refuses the call** instead of counting zero. Usage is kept per
persona, per day (midnight in the configured time zone, clock changes handled) and per hour
(delivered tasks). The harness counts tokens and steps but not cost: cost accounting is new code.

### 5.2 Limits

The [active persona definition](03-definitions.md#4-persona-definitions) sets daily cost, tasks per
hour and the per-task cost ceiling. Settings only supply defaults for new definitions, not live
overrides. Over a limit the persona is **paused**: its
"to do" tasks wait, and the coordinator tells the owner once. The owner resumes it, or the next day
resets the daily cost.

### 5.3 Coordinator

- **Work started by the system** (incident tasks, tasks from personas or workflows, the digest)
  has a limited budget. Incident tasks keep a reserved slot.
- **The conversation with the owner has no budget limit**: the owner is present and decides.
- Whenever the coordinator must stop because of its budget, the owner is **always told**: the
  engine sends one fixed message to General through the Telegram outbox ("Coordinator paused:
  daily budget for system tasks reached"), with no model involved.

### 5.4 Pauses, ceilings and sub-agents (owner, 2026-12-03)

- **Pausing a persona also holds new runs of its linked workflows** (state `held`, zoom 1): they
  resume when the persona does. A paused persona's workflows stop spending.
- **A cost ceiling per task**, configurable, stops a runaway session: the session is closed and the
  task becomes `failure`.
- **Sub-agents and workflow agent nodes count in their persona's budget**, not in the concurrency
  limit of 4 sessions; the harness keeps its limit of 4 sub-agents per session.

## 6. The owner's tasks, suggestions and reminders

**As built.** The owner's tasks are on the page. A due date creates no reminder. Reminders are timers of
their own: when due, they leave a notice on the page. Reminders on Telegram and suggestions are planned.

- The dispatcher delivers nothing to the owner. The owner's tasks appear in the web app's kanban and
  in the morning digest.
- A task with a due date creates **one** scheduled reminder, sent in the topic of the persona that
  created the task (the linked persona for a workflow; General as fallback). Before sending, the
  reminder rechecks the task: closed, reassigned or with a moved due date means no reminder (or a
  rescheduled one).
- **Suggestions** past their expiry are cancelled silently by the sweep and at startup, and are
  excluded from the digest even before the sweep runs.

## 7. Reuse

**Historical**, 2026-12-03.

- Session start and next-turn delivery: the harness session service and the bus's next-turn
  command, as the current persona host uses them; created personas need their service started at
  runtime (today only built-in personas get one at startup).
- Wake loop: the current Ask dispatcher (notify plus poll) is the model, made concurrent.
- Restart: the Ask dispatcher's recovery already assumes sessions die with the process.

## 8. Checks

This is what the design wanted proven, not a list of existing tests.

| Contract | Proof |
| --- | --- |
| Only the dispatcher moves a task to running; other actors follow the transition table | transition rights test per actor |
| A task is delivered once, even with lost notifications or racing sweeps | duplicate notifications and concurrent sweeps |
| A crash after the delivery commit but before session start recovers one session without a second count | crash injection |
| A stalled session resuming after expiry cannot write or start an effect | pause a session past expiry, then resume |
| Lock expiry redelivers (at most twice) only if no effect was produced and none is in doubt; otherwise blocks with one task incident | no effect, produced effect, doubtful effect; watchdog, recovery and sweep racing |
| An unstarted reservation never charges twice | crash after reservation commit, recover twice across an hour boundary, then redeliver |
| Restart with 4 running tasks yields one summary incident | restart test |
| A turn ending without `finish` is reminded once, then blocked | fake model that never calls finish |
| Two receipt runs cannot close the same invoice | parallel runs on the same task |
| Concurrency limits hold; the incident slot stays free; topic conversations are not counted | 10 tasks for one persona, owner talking meanwhile |
| A model missing from the price table is refused | unknown model id |
| A persona over budget is paused and the owner told once; a paused coordinator produces one fixed message | fake costly model |
| A task whose assignee lost its rights goes to the coordinator | revoke between creation and delivery |
| A suggestion past expiry is cancelled within one sweep and never appears in the digest | expiry across downtime |
| A reminder is skipped or moved when its task closes or its due date changes | close the task before the reminder |
| Day and hour boundaries hold across a daylight-saving change | clock-change test |
