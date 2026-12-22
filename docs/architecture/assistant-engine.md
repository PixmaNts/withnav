# Assistant engine specification

Status: **in service** since release 0.10.0 (2026-12-21), except where a section says otherwise. First
written 2026-12-02; checked against the code of release 0.11.0 on 2026-12-22. Decision record:
[ADR 0017](../adr/0017-assistant-generic-engine.md).

This document specifies the engine behind the personal assistant (`crates/assistant`): how
outside events, workflows, personas, tools, rights and storage fit together so that any life-admin
domain (bills, calendar, reminders, watches, homelab, journaling...) is added as configuration and
reviewed code at the right trust level, not as new engine code. It states **what the product
needs**; how to build it (languages, database, sandbox, API formats, crate layout) is the job of
the technical specification ([section 12](#12-technical-specification-workstreams)). Technologies
already studied are listed as leads, not decisions, in [Annex A](#annex-a-technical-leads-not-decided).

It supersedes parts of the vocabulary in [ASSISTANT.md](../design/ASSISTANT.md) (see
[Vocabulary changes](#vocabulary-changes)). To install, configure and use the assistant, read its
[README](../../crates/assistant/README.md).

Each section starts with one status line:

| Status | Meaning |
| --- | --- |
| **In service** | in the code of release 0.11.0 |
| **In service in part** | the line says what is missing |
| **Planned** | specified and not built; no date unless one is given |
| **Postponed** | planned, and put off by a dated decision of the owner |
| **Historical** | kept for the reasons it gives; not kept up to date |
| **Abandoned** | dropped or removed; the line says when, and why if a reason was written |

Product principles carried over: assist, don't replace; reduce mental load; no nagging; one
question is answered once on any surface; suggestions expire silently; ask when ambiguous; a
one-off approval is rechecked against current state. One owner, self-hosted.

## Owner decisions since the first version

Status: **in force**. They win over any older text of this document.

- **An agent with automation tools** (2026-12-13, confirmed 2026-12-20). Mail is one example of use,
  not a feature of the product. The engine provides generic pieces; the workflows carry the domain.
  A new domain is assembled from the same pieces, under the owner's control.
- **No graphical editing of a workflow's logic for now** (2026-12-20). The page shows the graph and
  lets the owner move its boxes. A workflow is created and changed with the Coordinator.
- **The Coordinator chooses which workflows are pinned for a persona** (2026-12-20). A persona never
  pins its own tools. Pinning grants no right, and unpinning revokes none
  ([ADR 0034](../adr/0034-workflows-as-persona-tools.md)).
- **No suggestion of a replacement model** (2026-12-21). The owner picks it. The search of a model's
  capabilities on models.dev stays simple, and the owner accepts the result or not
  ([ADR 0027](../adr/0027-administration-providers-models.md)).
- **Postponed** (2026-12-21): cost budgets, which the model gateway handles; N2 extensions; Windows
  for the assistant.

## 1. Overview

Status: **in service**. The diagram shows release 0.11.0; N2 extensions, postponed, are not in it.

```mermaid
flowchart LR
    subgraph IN["Inputs"]
        clock["Clock<br/>(one instant, cron)"]
        done["Task finished<br/>by the owner"]
        note["Owner's note"]
        hook["Webhook<br/>(a signal, no data)"]
        http["HTTP source<br/>(host fetches, N1 shapes)"]
    end
    env["Event<br/>admitted once"]
    wf["Workflow runs"]
    guard["Guard<br/>(core)"]
    act["MCP tools and<br/>native reading tools"]
    kanban[("Kanban<br/>tasks, waiting")]
    disp["Dispatcher<br/>(deterministic)"]
    personas["Personas"]
    coord["Coordinator"]
    owner(("Owner"))

    IN --> env --> wf
    wf --> guard --> act
    wf -- "creates / updates task" --> kanban --> disp --> personas
    personas -- "call (execute right)" --> wf
    personas --> guard
    owner <-- "web app, Telegram" --> coord
    owner <-- "web app, Telegram topic" --> personas
    owner -- "answers a card" --> wf
    coord -- "proposes, on a card" --> wf
```

- **Inputs** produce events. Every event is admitted the same way.
- **Workflows** are tools composed of tools. They start on an event or when a persona calls them,
  and they answer quickly, like a tool call.
- **The kanban** is the shared task board between the owner and the personas. It holds everything
  that lasts (an invoice waiting for its receipt).
- **Personas** are agents with a role, tools, skills, a folder and memory.
- **The guard** (core code) checks every tool call of a workflow or a persona.

## 2. Actions, code levels and duration

### 2.1 Action types

Status: **in service**, except the LLM call, which is planned.

| Type | Meaning | Status |
| --- | --- | --- |
| Programmed | conditions, loops, mapping: deterministic | in service |
| Decision | a small decision model gives a short bounded answer | in service |
| Agent | the workflow's persona does one bounded job: a fixed goal, the tools listed in the step (16 at most), 1 to 20 turns, limits of time and output, and a typed result if one is declared | in service |
| LLM call | a fixed prompt without a persona | planned; an `agent` step without tools and with one turn covers the need today |

An `agent` step brings the persona's role and model. It has no conversation, no remembered facts and
no skills: the definition fixes everything the owner approves.

### 2.2 Code levels

Status: N0, N1 and N3 are **in service**; N2 is **postponed** (owner, 2026-12-21).

How much power code has, and how much trust it needs:

| Level | What | Requirements | Written by / activated by |
| --- | --- | --- | --- |
| N0 | Expressions: conditions, filters | pure: no access to anything but its inputs | coordinator, on owner request |
| N1 | Data-shaping code: format, (de)serialize, adapt, combine | no network, no files, no environment; bounded time, memory and output. The confinement is the interpreter's and the process's resource limits, not a system sandbox ([ADR 0021](../adr/0021-n1-worker-monty-supervised-process.md)) | coordinator, on owner request |
| N2 | Extensions written against the WithNav API: declare an input, declare a tool | isolated process: no access outside its folder, network only to declared domains through the broker; every effect through the guard | coordinator, on owner request; **created and updated only in the web app**; run-time commands reviewed by the decision model |
| N3 | Core engine: guard, storage, dispatcher | in the engine | the developers, reviewed and tested |

N2 carries the highest risk.

**N1 limits.** Defaults: 1 s of computation, 64 MB of memory, 1 MB of output, adjustable per step
within a ceiling (10 s, 256 MB, 8 MB). On overrun the run fails at that step without retry, and the
failure shows in the run history.

### 2.3 Duration

Status: **in service**.

**A workflow is a tool call: it answers quickly.** Its definition sets its execution allowance
(`limits.allowance_s`), a few minutes as a rule. Waiting does not count. A run may wait for:

- a card, until its deadline, including overnight during quiet hours;
- a workflow it called, 24 hours at most;
- a date or a delay set by a `schedule` step, 30 days at most.

Waiting for something from outside (an invoice's receipt) is a **kanban task**, not a running workflow
(4.4).

## 3. Inputs and events

### 3.1 One API

Status: **in service in part**. The general input API is planned: event kinds declared by the owner,
data in a webhook, several authenticated senders.

Every input admits its events through the same function of the engine. What exists:

| Input | Event | What it carries |
| --- | --- | --- |
| Clock | `clock.once@1`, `clock.cron@1` | no data; `now` is the scheduled instant (3.5) |
| Owner finishes a task | `kanban.owner_done@1` | no data; names one task at one revision, once |
| Owner's note | `owner.note@1` | a reference, a text, optional items; sent by the Coordinator at the owner's request, if it was granted that tool |
| Webhook | `webhook.wake@1` | no data; one source per home, for one workflow, on the local machine only |
| HTTP source | `source.<id>@1` | the fields declared by the source (3.7) |

A data-free event is a wake-up: the workflow then reads what it needs with a tool. This is how a
workflow reads mail today, through an MCP server granted to its persona.

### 3.2 Event envelope

Status: **in service**.

| Field | Meaning |
| --- | --- |
| source | the input instance that emitted it (authenticated) |
| id | unique within the source; deduplication key |
| kind@version | the declared event kind and schema version |
| occurred / received | when it happened, when it was admitted |
| trust | assigned from the authenticated channel, never from the payload |
| payload | validated against the kind's schema |
| evidence | an optional reference to the original |

An event is admitted once per source and id. The same id with different content is recorded as a
conflict, not a new event. For an HTTP source, the first content seen for an id wins.

### 3.3 Source health

Status: **in service**, on the page.

An HTTP source reports, per check, **checked** or **couldn't check**, with the reason and the last
success. A failed source is never read as "nothing new". Source health is separate from events.

### 3.4 Injection filter on mail

Status: **abandoned**, 2026-12-22. The filter was removed with the built-in mail reader, because mail
is an ordinary use of workflows and of the MCP servers granted to personas, and this path bypassed
both.

Text from outside keeps a mark instead: a task whose title, data or result comes from an event, a
tool, a called workflow or an `agent` step holding tools is shown, and given to a persona, as outside
text to report and never to follow ([ADR 0037](../adr/0037-workflow-native-tools-and-text.md)).

### 3.5 Time

Status: **in service**.

- The **clock** starts a workflow at one instant or on a recurring schedule: five cron fields and an
  IANA time zone.
- Inside a run, a `schedule` step makes **the same run** wait for a delay or a date. It emits no event.
- **Catch-up after downtime**: by default, all missed occurrences of one schedule produce a
  **single** run when the assistant comes back (the 08:00 digest missed while the host was off from
  06:00 to 10:00 runs once at 10:00). A schedule may choose `all` (every occurrence, 24 at most) or
  `skip` instead.
- **Time zone**: the owner's zone is a setting, Europe/Paris by default. A schedule keeps the zone
  written in its definition ([ADR 0038](../adr/0038-time-zones.md)). Daylight-saving changes are
  handled: a 02:30 occurrence on a day where 02:30 does not exist runs at 03:00.
- A **reminder** is not a workflow event. It is a timer that leaves a notice on the page when due; it
  starts nothing. Sending reminders on Telegram is planned.

### 3.6 Owner messages

Status: **in service**.

The owner's free messages are not workflow events. In a Telegram topic they go to that topic's
persona; in the private chat and in General they go to the Coordinator. In the web app the owner talks
to any persona. Each Telegram place keeps its own conversation, also listed in the web app. The
persona calls a workflow if needed (free text needs a model to be shaped).

### 3.7 HTTP sources

Status: **in service** since 2026-12-20 ([ADR 0032](../adr/0032-http-input-sources.md)).

A source reads one public JSON address on a schedule. The Coordinator proposes it; the owner approves
its exact address, schedule and program on a card. The host makes the request, an N1 program without
network access shapes the answer into one event, and one field of that event is its identity, so the
same item starts a workflow once. The owner can stop a source for good; only a new approval starts it
again. Not covered: addresses that need a key, private addresses, several events per read.

## 4. Workflows

### 4.1 A workflow is a tool

Status: **in service**. A call "in the background", whose result wakes the persona later, is planned.

A workflow is a tool composed of tools: conditions, loops, decisions, agent steps, N1 transforms, MCP
and native tools, kanban updates, questions to the owner and calls to other workflows. It is started:

- **by an event** it is subscribed to; or
- **by a persona** holding the execute right; or
- **by another workflow** (at most five levels, never in a circle).

The persona named by a workflow is the one it runs as: its tools and its `agent` steps are that
persona's.

**How a persona sees workflows** ([ADR 0034](../adr/0034-workflows-as-persona-tools.md)). A pinned
workflow is a tool of its own in the persona's conversation. The others it may call are found with
`workflow_search` and called with `workflow_call`. The Coordinator chooses the pins when it proposes
the workflow, and the owner approves them on the card. A pin is a choice of context: the execute right
alone decides.

First example of the owner (2026-12-02), kept as **the aim, not as what exists**. Three parts differ
today: the mail is read by a scheduled workflow through an MCP tool, not received as an event; a
workflow cannot set a reminder; and the persona's answer lands on the task, sent on Telegram only if
the workflow asked for it.

A mail saying "Rdv confirmé" → workflow **Agenda** (event) → creates a kanban task for persona **Chronos** ("a new event was received") → Chronos calls workflow
**Triage** and waits for its result → calls workflow **Add to reminders** → sends on its Telegram
topic "Agenda": "A reminder was created for your appointment of ...".

```mermaid
sequenceDiagram
    participant M as Mail input
    participant A as Workflow Agenda
    participant K as Kanban + Dispatcher
    participant C as Persona Chronos
    participant T as Workflow Triage
    participant R as Workflow Add to reminders
    participant G as Guard + Telegram

    M->>A: event "Rdv confirmé" (subscription)
    A->>K: task for Chronos: "new event received"
    K->>C: deliver task (new session)
    C->>T: execute (reads outputs only)
    T-->>C: triage result
    C->>R: execute
    R-->>C: reminder created (scheduled event)
    C->>G: send on topic "Agenda"
    G-->>C: sent
    C->>K: task done
```

### 4.2 Definition

Status: **in service in part**. Planned: the `llm` step, retries and a branch taken on failure.

A definition is a **sequence of steps** stored as data; a branch or a loop contains its own steps.
The page draws it as a graph. Step types:

| Step | Purpose |
| --- | --- |
| `if` | a condition (N0) and its two branches |
| `loop` | bounded iteration over a list: one loop per workflow, 100 items at most. Its body refuses `output`, `find_tasks`, `agent`, `call`, `schedule` and another loop |
| `transform` | N1 code |
| `decide` | decision model, bounded answer, explicit `unsure` outcome |
| `agent` | the workflow's persona with a goal, the tools declared in this step and limits (2.1) |
| `tool` | call an MCP tool, or a native tool that only reads (`read`, `grep`, `glob`, `fetch`). The answer is kept as declared fields or as a text of a declared size |
| `call` | call another workflow and get its outputs |
| `task` | create, find or update a kanban task |
| `find_tasks` | look for waiting tasks and take the branch `none`, `one` or `several` |
| `seen` | remember keys from one run to the next (below) |
| `schedule` | make this run wait for a delay or a date |
| `ask` | a question to the owner: context, up to 4 options; pauses the run until the answer or the deadline |
| `output` | write a declared output |

A step that fails ends the run. The exact syntax is the JSON Schema
`crates/assistant-core/schemas/workflow.json`; the Coordinator learns it from its skills, in
`crates/assistant/assets/skills/`, and writes the definition during the conversation with the owner.

**Keys already seen** ([ADR 0030](../adr/0030-seen-keys-across-runs.md)). A `seen` step checks or adds
a key the workflow computes, such as an offer's address. The keys belong to the workflow, outlive its
versions, and are not visible to another workflow. A set keeps its 10,000 newest keys.

### 4.3 Declarations and outputs

Status: **in service in part**. Planned: a choice of sensitivity, optional output fields, and the list
of the readers of a changed output on the card.

Each workflow declares the events it subscribes to, its **outputs**, the tools it uses, its limits,
and a decision model for each `decide` step (the setting fills it at the proposal when it is absent).
`sensitivity` has one value, `private`, and changes nothing. The model of an `agent` step is the
persona's.

How outputs behave:

- An output is a text, a number or a boolean, written on every route of the workflow.
- A workflow that calls another records the outputs it expects. If the called workflow changed them,
  the call fails.
- An output is stored with the time of the event that triggered it, so the **latest output** is the
  one whose event is the most recent, not the one that finished last.

### 4.4 Long waits live in the kanban

Status: **in service** ([ADR 0028](../adr/0028-waiting-tasks-across-runs.md)).

A workflow never waits for an outside event. A follow-up that lasts is a kanban task in the
**waiting** state (6.1), describing what it waits for. A workflow started by the awaited event looks
for the matching waiting task and updates it.

Example (owner, 2026-12-02), simplified. « Mail input » stands for whatever starts the workflow; today
it is a schedule that reads the mailbox through an MCP tool.

1. An invoice mail arrives → workflow **New invoice** creates a task "EDF invoice, €82, due 15/01",
   assigned to the owner, state **waiting** (for the payment receipt). The date is part of the title: a
   workflow does not fill a task's due date.
2. Weeks later a receipt mail arrives → workflow **Receipt** looks through the waiting invoice
   tasks, finds the matching one, records "receipt received on <date>, mail <id>" and moves the
   task to **done**.

When several waiting tasks match and nothing identifies one precisely (reference, amount), the
workflow asks the owner instead of guessing.

```mermaid
sequenceDiagram
    participant M as Mail input
    participant N as Workflow New invoice
    participant K as Kanban
    participant R as Workflow Receipt

    M->>N: invoice mail
    N->>K: task "EDF invoice" (waiting: receipt)
    Note over K: days or weeks
    M->>R: receipt mail
    R->>K: search waiting invoice tasks
    K-->>R: matching task
    R->>K: record receipt, state done
```

A persona that calls a workflow waits for its result, for at most the workflow's allowance and never
more than 30 minutes. A run still going then answers `running` with its id and continues. A run that
uses up its allowance ends `timed_out`.

### 4.5 Restart

Status: **in service**.

When the assistant restarts in the middle of a run:

- The result of each node is saved before the next node starts.
- A node interrupted **before** anything left the assistant (no message sent, no outside call) is
  run again.
- A node interrupted **after** an outside effect started gets the "unknown outcome" treatment
  (6.5): never resent automatically.
- A finished LLM call or decision is not called again: its saved result is reused.
- An interrupted **`agent` step** starts again only if none of its tool calls may have acted.
  Otherwise the run ends with an unknown outcome (6.5).
- An interrupted **persona task** is failed and never started again by itself; the owner relaunches it
  ([ADR 0029](../adr/0029-automatic-tasks.md)).

A home **restored from a backup** starts nothing again: its unfinished runs are stopped and one incident
tells the owner ([ADR 0040](../adr/0040-automatic-backups.md)).

### 4.6 Fan-out

Status: **in service**.

An event that matches several workflows runs all of them, independently. Each consumes the event
once; one's failure does not block the others. If two workflows both send a message for the same
event, two messages go out; this is accepted (to revisit if it happens in practice).

### 4.7 Modification

Status: **in service**, in the form of [ADR 0024](../adr/0024-workflow-modification.md). The first
design, which let every run end before a change ("drain"), was abandoned on 2026-12-16.

A change is a **new version** of the whole definition, proposed on a card that shows the difference.
Once the owner approves:

- the new version is active at once, and new events run on it;
- a run already admitted finishes on the version it started with;
- a card based on a version that is no longer the active one is withdrawn.

A refused or expired card changes nothing. Every version is kept. Going back to one proposes its
content as a new version, on a card like any other ([ADR 0026](../adr/0026-workflow-rollback.md)).

### 4.8 Writes

Status: **in service**. Payments are not designed.

A workflow does what its definition says, including writes with external effects (a workflow built
to send a mail sends it): its purpose was reviewed when it was created. An MCP call also needs a
written permission rule of the persona, since nobody is there to answer a question. Where the owner
wants a checkpoint, the definition uses an **`ask`** step. Payments are a special case, not designed
yet.

### 4.9 Validation

Status: **in service**.

- **Test cases.** The Coordinator, or the owner from the card, runs a proposal on 1 to 20 synthetic
  events, with canned answers for models, tools, called workflows and questions. The real engine runs
  them in a private copy in memory: nothing is sent. A pass proves the wiring, not the quality of the
  real answers.
- **Preview of a change.** A proposed change is replayed on the latest real events of its workflow, on
  a copy of the current tasks. It stops before the first step that would call a tool, a model or a
  transform. It is not offered for a new workflow, which has no past event.

There is no universal simulator, by the owner's choice (2026-12-20).

### 4.10 Pausing, retiring, cancelling and the daily cap

Status: **in service**. These actions are the owner's alone, on the page; no tool does them.

- **Pause** keeps new work from starting; what already started goes on. The page says, for each kind of
  trigger, what will be caught up at the resume.
- **Retire** takes a workflow out of service. No trigger starts it and no persona can call it; admitted
  runs finish; its history, versions and settings stay. Bringing it back catches up on nothing.
- **Cancel** ends one run. A run that is executing stops at its next step; a call already sent is not
  cut.
- **Daily cap** (`limits.runs_per_day`, optional). Once reached, and until midnight in the owner's time
  zone, a schedule's occurrence is skipped, and a note, a webhook event or a call is refused. A task
  the owner finishes does not start the workflow.

## 5. Personas

### 5.1 Built-in personas

Status: **in service in part**. Planned: the incident tools of the Coordinator (6.4).

- **Coordinator**: the owner's main conversation. It reads the engine's tasks, workflows, runs and
  cards, creates tasks, proposes workflows and HTTP sources, and tests its proposals, **only on the
  owner's request**. It never takes initiative. A proposal does nothing until the owner approves its
  card (6.3).
- The owner may also grant it tools that no built-in definition holds: hand a goal to another persona
  now, run a workflow on a note, draft a persona or a mission (which the owner then saves), and list
  what the host is made of.
- **Dispatcher**: **deterministic code, not a model**. It starts the board's automatic tasks (6.2). It
  holds no rights of its own and cannot be prompted.
- **Budget, Ops and Shopper** ship as example personas. The owner can change or delete them.

The owner creates the other personas from the page, or from a draft of the Coordinator.

### 5.2 A persona

Status: **in service in part**. Planned: a private key-value store. **Postponed** (2026-12-21): the daily
cost budget.

A persona is an agent file, `config/personas/<id>.md`: a role, a model, tools granted one by one or by
group, MCP servers, a folder and a few switches. The owner edits it from the page. It is not a
versioned definition and needs no card; the owner's save is the approval. No persona holds a shell,
direct network access (`fetch`) or a local MCP program by default; the owner may grant them, and they
are **not confined** to the persona's folder (7.4). Its environment:

- a **private folder**, where its file tools work. Outside it, a file tool acts only in the owner's own
  conversation, with the owner's permission card or a rule the owner made; a write is allowed once per
  card. A session the owner takes no part in (a task) never leaves the folder with those tools;
- a **memory**, off by default: facts the owner writes on the page, or asks the persona to remember.
  Another persona does not read them.

A persona works on a task, on a mission the owner scheduled, on a goal the Coordinator hands over, or
in the owner's conversation. **Each task runs in its own session**: a persona waiting on a workflow is
never muted. Coherence across sessions comes from its memory, not from one endless session. A persona
never modifies a workflow.

The owner creates, names, pauses and deletes personas from the page
([ADR 0036](../adr/0036-persona-lifecycle.md)).

**Limits.** The number of automatic tasks at a time and per hour is bounded for each persona. Models'
cost is not measured: budgets are left to the model gateway.

### 5.3 Telegram topics

Status: **in service**. The assistant does not create topics: the owner links each topic to a persona.

One topic belongs to one persona (a persona need not have a topic). A message in a topic goes to
that persona; General and the private chat go to the Coordinator.

## 6. Kanban, waking and incidents

### 6.1 The shared kanban

Status: **in service in part**. Planned: suggestions (a task type that expires silently).

One board shared by the owner and the personas. The owner sees it in the web app, adds tasks for a
persona, and personas and workflows can assign tasks to the owner ("pay EDF, €82"). A task records
its creator, assignee, state, data, result and evidence. A task may wait for up to 8 earlier tasks: it
does not start until each is done. **The kanban task is the follow-up item**: there is no separate work
item type.

Task states and who moves them:

| From → to | Who |
| --- | --- |
| to do → running | the engine only, when a turn starts (the owner's « Lancer » or the dispatcher) |
| running → done / failure / blocked / cancelled | the engine, when the turn ends or is stopped |
| waiting → done / to do | a workflow that receives what the task waits for, or the owner |
| to do → done | the owner, or a workflow that runs as the same persona as the workflow that created the task |
| failure → running | the owner's relaunch, after a confirmation |
| any except running → to do / waiting / done / cancelled | the owner |

- **Waiting**: the task waits for something outside the assistant's control and that is expected
  (a receipt, a date). Nothing is wrong.
- **Blocked**: something prevents progress and someone must act (a call that needed the owner's
  approval). It always carries a reason. The owner puts it back to do.

```mermaid
stateDiagram-v2
    [*] --> ToDo: created
    [*] --> Waiting: created by a workflow
    ToDo --> Running: started by the owner or the dispatcher
    ToDo --> Done: closed by the owner or its workflow
    Running --> Done
    Running --> Failure
    Running --> Blocked: reason recorded
    Running --> Cancelled: stopped by the owner
    Waiting --> Done: awaited event handled
    Waiting --> ToDo: needs more work
    Blocked --> ToDo: owner
    Failure --> Running: owner relaunches
    Failure --> ToDo: owner reopens
    ToDo --> Cancelled
    Waiting --> Cancelled
    Blocked --> Cancelled
    Done --> [*]
    Cancelled --> [*]
```

**No double processing.** Starting a task takes a lock that lasts longer than its turn may. If the
assistant stops, or the turn is lost, the task becomes a **failure**. It is never started again by
itself, because it may already have acted. When a call of the turn may have acted without a known
result, one incident tells the owner what to check.

### 6.2 Waking

Status: **in service in part**. Planned: an incident that wakes the Coordinator, and the return of a
background call's result to its caller.

A workflow, the owner or another persona gives work to a persona by creating a task assigned to it.
The board starts that task by itself only when **the persona's « Tâches automatiques » switch is on**
(off by default) and the task was created by the owner, by a persona, or by a workflow whose approved
step says so ([ADR 0029](../adr/0029-automatic-tasks.md)). Otherwise the owner starts it by hand.
Two other paths start a persona's turn, each on a task of its own: the owner's scheduled missions, and
the Coordinator's delegation. The owner's messages are a separate, authenticated entry point and reach
the persona directly.

```mermaid
flowchart LR
    wf["Workflow"] -- "task for persona" --> kanban[("Kanban")]
    other["Another persona"] -- "task" --> kanban
    ownerweb(("Owner")) -- "task" --> kanban
    kanban --> disp{"Dispatcher (deterministic):<br/>switch on, limits, persona not paused?"}
    disp -- "yes" --> session["New persona session<br/>(one per task)"]
    disp -- "no" --> wait["Stays to do, with the reason;<br/>the owner may start it by hand"]
    ownerweb -- "Lancer" --> session
    owner(("Owner")) -- "message<br/>(direct, separate session)" --> chat["Persona conversation"]
    session -. "shared memory" .- chat
```

### 6.3 Authorization requests ("cards")

Status: **in service in part**. Planned: approving a workflow or a source from Telegram.

A **card** is an authorization request with the context, the request and up to 4 options. It is
answered once.

| Card | Answered |
| --- | --- |
| A proposed workflow version or HTTP source | in the web app |
| A question of an `ask` step | in the web app or with a Telegram button |
| A persona's permission question, in the owner's conversation | in the web app |

- **Every change of a workflow or a source** goes through a card showing the exact change. A free-text
  "yes" in a chat is never enough (defence against injected instructions). Personas, secrets, models
  and settings are changed by the owner himself, from a paired browser; no tool changes them.
- **A card is bound to the exact change it shows.** Example: the card shows "workflow Invoices:
  adds a mail to the accountant"; before the owner answers, the draft gains a second recipient. The
  owner's "Yes" must not approve a version they did not see, so the old card is withdrawn and a new
  one is sent. A "Yes" applies once.
- **No answer by the deadline counts as a refusal**, not a permanent one: the request can be asked
  again later. The definition says what the run does on refusal; by default, no effect.

```mermaid
stateDiagram-v2
    [*] --> Pending: card created
    Pending --> Approved: owner picks an option
    Pending --> Refused: owner refuses
    Pending --> Expired: no answer by the deadline
    Pending --> Withdrawn: run cancelled or change edited
    Expired --> Refused: treated as refusal
    Approved --> [*]: change or effect applied once
    Refused --> [*]: refusal branch (default no effect), may be asked again later
    Withdrawn --> [*]
```

### 6.4 Watchdog

Status: **in service in part**. Planned: an incident that wakes the Coordinator, with tools to act on it
(cancel a run, disable a workflow, pause a persona).

- A run over its allowance ends `timed_out`. A run that no longer moves is marked on the page.
- A workflow whose runs fail or time out three times in a row becomes **invalid**: it starts nothing
  more until the owner approves a new version. Cancelled runs, withdrawn rights and an MCP server that
  cannot be reached do not count.
- The third failure leaves an incident on the board, as an unknown outcome does (6.5). With
  notifications on, Telegram tells the owner, one line
  per problem and not one per run.

### 6.5 Unknown outcomes

Status: **in service**.

A call whose outcome is unknown (e.g. a power cut while an MCP tool runs) is never sent again
automatically. The run stops, one incident records the call, and the owner decides. A tool that only
reads is the exception: it is called again.

## 7. Rights, secrets and the guard

### 7.1 Inputs and workflows

Status: **in service**, in this form.

A workflow receives the events it subscribes to; the owner approves the subscription with the
definition. A persona has no access to inputs. It reads outside data only through its own tools.

### 7.2 Rights on a workflow

Status: **in service in part**. Planned: a right to read outputs without the right to execute, and
temporary rights.

| Right | Holder | Status |
| --- | --- | --- |
| execute (returns the outputs of the call) | the personas the approved definition allows | in service |
| read outputs without executing | personas granted it | planned |
| read definition (steps, conditions, questions, prompts) | Coordinator | in service |
| propose a change | Coordinator | in service |
| approve, pause, retire | the owner | in service |

```mermaid
flowchart LR
    input[("Event, tools<br/>e.g. a mailbox")]
    wf["Workflow<br/>(declared outputs)"]
    out[("Outputs<br/>+ history")]
    persona["Persona"]
    coord["Coordinator"]

    input -- "read" --> wf
    wf --> out
    persona -- "execute" --> wf
    out -- "outputs of its call" --> persona
    persona -. "no access" .-x input
    coord -- "read definition,<br/>propose a change (card)" --> wf
```

The owner sees and withdraws a workflow's rights in Administration › Droits. A withdrawal applies at
the next call, and only a card that names the right gives it back.

**Executing a workflow never grants access to its inputs.** The executor sees only the declared
outputs. Otherwise a model could bypass the workflow and read raw data directly. A **current fact**
("backup OK at 07:00") is a workflow's latest output with its date; its freshness is the output's
age. The **journal** (meals, mood, prices) is a workflow's output history. Outputs are not erased by
age.

**Whose rights act.** A workflow acts with **its own rights**, those the owner validated when it
was created, whether an event or a persona started it; the persona only needs the execute right.
When a persona calls a tool directly, it acts with its own rights. An `agent` step can use only the
tools declared in it. A `tool` step needs more: the workflow's right, the persona's own grant of that
tool, and, for an MCP call or a `fetch`, a written permission rule.

Temporary rights (planned) expire at a date or at the end of a given task, chosen when granted; never
silently extended.

### 7.3 Guard rule

Status: **in service** for `tool` steps. A persona's own calls and the calls of an `agent` step follow
their own checks: see [rights, guard and secrets](assistant-tech/06-rights-guard-secrets.md#2-the-guard).

An effect passes only if:

1. the actor holds the right on the tool or workflow (inside a workflow: the workflow's own
   rights; outside: the persona's rights);
2. inside a workflow, the workflow declares that actuator;
3. none of these rights is revoked;
4. for a file tool, the fixed floor is respected (7.4);

all checked **at the moment of the effect**, against current state. Each effect ends as sent,
failed or unknown.

```mermaid
flowchart TD
    effect["Tool call requested"] --> r1{"Actor holds the right?<br/>(workflow or persona)"}
    r1 -- no --> deny["Refused"]
    r1 -- yes --> r2{"Inside a workflow:<br/>actuator declared?"}
    r2 -- no --> deny
    r2 -- yes --> r3{"Any right revoked?"}
    r3 -- yes --> deny
    r3 -- no --> r4{"File tool: fixed floor respected?"}
    r4 -- no --> deny
    r4 -- yes --> send["Effect recorded, then sent"]
    send --> sent["Sent"]
    send --> failed["Failed"]
    send --> unknown["Unknown:<br/>never resent,<br/>owner told once"]
```

An MCP tool is always treated as one that may act: the engine knows of no tool that is safe to repeat,
except its own reading tools.

### 7.4 Fixed floor

Status: **in service for the file tools only**. A shell and local programs are not under this floor.

Whatever the rights, the file tools of a persona or a workflow cannot reach the assistant's database,
configuration (persona definitions and skills included), backups, secret store or a credential,
whatever path or link names them; nor write in a skill or agent folder; nor leave the persona's folder,
except in the owner's conversation with the owner's approval (5.2).

**What this floor does not cover.** `bash` and a local MCP program run with the account of the service.
They can read and write whatever that account can, and reach the network. No persona holds them by
default. In a persona's conversation each `bash` call goes through the permission flow; in an approved
`agent` step that lists `bash`, the approval of the workflow is the permission. Grant them as you
would give access to the account.

N2 extensions, when they exist, will be limited to their declared domains (section 8).

### 7.5 Secrets

Status: **in service in part** ([ADR 0033](../adr/0033-encrypted-secrets-vault.md)). Planned: provider
keys in the vault, rotation of the vault key, scope and expiry of a secret, a one-time entry link.

- **A secret is used by its name.** A configuration names it (`{secret:github_token}` in the MCP
  servers' file) and the host puts the value in when it connects. An MCP server's answers are cleared
  of the values declared for it.
- **Entry**: in Administration › Secrets, in a paired browser. Never a value in a chat. No route
  returns a value.
- **Storage**: named secrets are encrypted in a vault file, under a key kept outside the assistant's
  home and its backups. Names and dates are not secret.
- **Provider keys are not in the vault.** Typed on the page, they are stored in clear in a private file
  (`config/auth.json`), which a backup contains. They can come from a systemd credential instead.
- **A missing or wrong vault key** does not stop the assistant: everything that needs a named secret is
  refused, and the page and `assistant health` say why. If the key is lost, the secrets are lost and the
  owner enters them again; there is no recovery key (it would be a second way in).

## 8. N2 extensions

Status: **postponed** (owner, 2026-12-21). **None of this section is built.** It is the design to start
from, detailed in [zoom 8](assistant-tech/08-n2-extensions.md). An HTTP source (3.7) and the MCP servers
granted to personas cover part of the need today.

An extension is a manifest (declared inputs and tools, network domains, secret names, data schemas),
code and tests on fake data, written against the WithNav extension API. The coordinator writes it
on the owner's request.

- **Creation and update happen only in the web app**, on a page that shows the declarations, the
  diff from the previous version and the test results. Creating an extension includes setting up
  its authorizations (which workflows and personas may use it, which of its calls need the owner's
  approval at run time).
- **At run time**, when a workflow declares an authorization request before an N2 call, that
  request goes to Telegram like any other card (6.3).
- The broker holds the exact outgoing request for review and checks the guard again at dispatch.
  A goal-consistent read may pass without a card. A write may do so only when the approved
  definition explicitly declares the operation reversible, the decision model confirms both
  reversibility and goal consistency, and the guard passes. Otherwise it needs a card where
  escalation is allowed; a guard refusal is final. Only the broker injects credentials; the
  extension receives no raw secrets.
- It runs in an isolated process; every effect it requests passes the guard. **N2 stays disabled
  until its isolation is verified on the target host.**

```mermaid
flowchart TD
    ask(("Owner asks<br/>the coordinator")) --> draft["Coordinator writes manifest,<br/>code and tests"]
    draft --> page["Web app creation page:<br/>declarations, diff, tests,<br/>authorizations"]
    page --> card{"Owner approves<br/>(card)"}
    card -- no --> stop["Not installed"]
    card -- yes --> active["Extension active"]
    active --> invoke["Run time: a workflow calls it"]
    invoke --> wfcard{"Workflow declares<br/>an authorization?"}
    wfcard -- yes --> tg["Telegram card"] --> review
    wfcard -- no --> review{"Goal-consistent read or<br/>declared and confirmed<br/>goal-consistent reversible write?"}
    review -- yes --> guard{"Exact request passes<br/>guard at dispatch?"}
    review -- "needs approval" --> esc{"Owner approves<br/>held request?"}
    esc -- yes --> guard
    esc -- no --> refused["Not sent"]
    guard -- no --> refused
    guard -- yes --> run["Broker sends exact request"]
```

## 9. Storage

Status: **in service** ([ADR 0018](../adr/0018-assistant-sqlite-storage.md)).

What the assistant keeps, in one SQLite file (`engine.db`) unless said otherwise:

| Store | Holds |
| --- | --- |
| Events | admitted events, once per source and id; conflicts |
| Kanban | tasks, incidents, waiting keys, dependencies |
| Workflow outputs | outputs with dates: latest = current fact, history = journal |
| Schedules | waits of runs, reminders, missions. A cron schedule needs no row: it is computed from its definition and the last admission |
| Definitions | every version of workflows, HTTP sources and event kinds |
| Runs and history | runs, saved step results, traces |
| Rights | the rights of each workflow version and their withdrawal |
| Effects | each tool call and its outcome: sent, failed, refused, unknown |
| Keys already seen | per workflow |
| Settings | model catalogue and assignments, retention |
| In files | persona definitions and folders, the secrets vault, provider keys, Telegram and MCP configuration |
| In other databases | conversations (one per persona), remembered facts and permission rules, paired browsers |

**Retention** ([ADR 0035](../adr/0035-run-retention.md)): event contents and step results are erased 30
days after the end of their run; the duration is a setting. What prevents a duplicate stays. A shorter
duration for one workflow is planned.

**Backups** ([ADR 0040](../adr/0040-automatic-backups.md)): the whole home, every night, 7 kept, on the
same disk.

**Mail is not stored by the assistant.** There is no mail reader. A workflow that reads mail through an
MCP server keeps only the fields its steps declare.

## 10. Surfaces

### 10.1 Telegram

Status: **in service in part**. Planned: reminders, and the approval of workflows.

- **Conversations**: the private chat and General talk to the Coordinator, a topic to its persona. Text
  only. `/new` starts afresh.
- **Questions** of `ask` steps, with one button per option.
- **Notifications**, off by default: one line per problem, and the result of a task when the owner, or
  the approved workflow, asked for it.
- **Morning summary**, built from the assistant's data without a model.
- **Quiet hours** (22:00–08:00 by default): non-urgent messages arrive without sound; urgent questions
  notify. A card gets an absolute deadline at creation: one hour later, except a non-urgent card
  created during quiet hours, which expires one hour after they end. Delivery and opening the card do
  not move that deadline.

### 10.2 Web app

Status: **in service**. The six screens of release 0.11.0:

1. **Aujourd'hui**: what needs the owner: cards, tasks, notices.
2. **Travail**: the kanban, reminders and missions.
3. **Workflows**: graph, steps, versions, run history, proposals and their tests, HTTP sources and
   their health.
4. **Conversation**: with any persona.
5. **Personas**: role, model, tools, folder, memory, automatic tasks.
6. **Administration**: models and providers, secrets, MCP servers, rights, devices, Telegram, webhook,
   backups, retention, time zone, updates.

Planned, with N2: the page that creates an extension. Later: a workflow may ship its **own web UI**, so
the interface grows without designing everything upfront.

## 11. User stories

Status: stories 2, 4, 9, 11 and 14 are **in service**. In part: 1 (a source or an MCP server, not
any input), 3 (test cases for a new workflow, past events for a change only), 5 (a persona that calls a
workflow sees only its outputs, but a persona granted a mail server reads mail), 6 (workflows and
sources go through a card; the owner grants the rest himself on the page), 7 (a paired browser instead
of a one-time link), 10 (no suggestions), 12 (HTTP sources, on the page), 15 (no budgets; Telegram, MCP
servers and task limits apply at the next start). **Postponed**: 13 (N2).
**Abandoned**: 8 (removed with the mail filter, 2026-12-22).

1. As the owner, I want to connect a new input (e.g. a mailbox) by asking the coordinator, so that
   I never edit configuration files.
2. As the owner, I want to describe a workflow in plain words ("if a mail says X, do Y") and have
   the coordinator turn it into a definition I can read, so that automations stay understandable.
3. As the owner, I want to see what a new workflow would have done on my recent mails before I
   activate it, so that I trust it before it acts.
4. As the owner, I want to create a persona (e.g. Chronos for my calendar) with its own topic,
   tools and memory, so that each domain has one voice.
5. As the owner, I want a persona to see only the outputs of the workflows it runs, never my raw
   mails, so that a model cannot bypass the rules I set.
6. As the owner, I want every new right, secret or extension to come as a card with the exact
   change and a Yes button, so that an injected instruction can never pass as my consent.
7. As the owner, I want to give an API token through a one-time web page, so that no secret ever
   lands in a chat history.
8. As the owner, I want a suspicious mail to be set aside for my review instead of processed, so
   that a malicious message cannot drive my assistant.
9. As the owner, I want to add a task for a persona in the kanban and see the tasks personas assign
   to me, including those waiting for something, so that we share one to-do board.
10. As the owner, I want a morning digest with what happened and the suggestions still open, and
    silence at night except for urgent questions, so that the assistant reduces my mental load.
11. As the owner, I want to be told once, with context, when something is stuck or when a send may
    or may not have happened, so that nothing fails silently and nothing is sent twice.
12. As the owner, I want a sensor or source that couldn't be checked to show as such, so that I
    never mistake a broken source for "nothing new".
13. As the owner, I want to ask the coordinator for a new tool that talks to an outside API and
    activate it after reading its declared domains and test results, so that the assistant grows
    without me writing code.
14. As the owner, I want to see each run of a workflow (path, decisions, effects), so that I can
    understand and fix what it did.
15. As the person responsible for the deployment, I need a settings page (models and providers per
    role, API keys, decision model, budgets, quiet hours, time zone, appearance, Telegram bot and
    topics, data retention), so that I can run the assistant without editing files or restarting it
    by hand.

## 12. Technical specification workstreams

Status: **done**, except N2 (postponed). The answers are in the
[technical specification](assistant-tech/README.md) and the ADRs from 0018 on. This table keeps the
questions as they were asked on 2026-12-02.

| Workstream | Questions | Product needs that judge the answer |
| --- | --- | --- |
| Data and storage | database, schema of each store (9), migrations, backups | one host, restart-safe (4.5), retention (9), no secret readable without the vault key (7.5) |
| Run execution | how a run saves node results, resumes and records effects | 2.3, 4.5, 6.5; never resend an effect of unknown outcome |
| Kanban and dispatcher | task model, locks, delivery, budgets | 6.1, 6.2, 5.2 daily budget |
| Definitions | syntax of workflow, persona and extension definitions; validation; simulation | readable by the owner (story 2), diffable for cards (6.3), 4.9 |
| N0 / N1 code | expression language; sandbox for data-shaping code (JS, Python, Wasm...) | 2.2 requirements and N1 limits; code the coordinator can write reliably |
| N2 extensions | extension API, language, transport, process isolation, network allow-list | 2.2, 7.4, 8; verifiable on the target host |
| Rights and guard | how rights, grants and revocations are stored and checked | 7.1–7.3, checked at the moment of each effect |
| Secrets | vault, encryption, key custody | 7.5 |
| APIs and formats | input API, web app API, extension API: JSON Schema, protobuf, gRPC... | one input API (3.1), versioned event kinds (3.2) |
| Software architecture | crates and boundaries, reuse of the shared WithNav harness | WithNav behaviour unchanged; N2 outside the engine process |
| Surfaces | Telegram cards and topics, web app screens, settings | 6.3, 10 |
| Tests, proofs, contracts | what is tested how, which properties are proven, which contracts each boundary guarantees | every decision of this document has a check |

## 13. Out of scope (for now)

Status: **in force**.

- Payments (special case, to design).
- More than one owner.
- Workflow-provided web UIs (after the first version).
- A dedicated digest persona (possible later).
- Graphical editing of a workflow's logic, cost budgets and Windows for the assistant (see
  [Owner decisions](#owner-decisions-since-the-first-version)).

## Vocabulary changes

Status: **in service**. Relative to [ASSISTANT.md](../design/ASSISTANT.md):

| Earlier term | Now |
| --- | --- |
| Work item | kanban task |
| Decision | authorization request ("card") or a question |
| Reminder | a timer that leaves a notice |
| Watch | a workflow on the clock or on an HTTP source |
| Long-running workflow waiting for an event | kanban task in "waiting" plus a workflow on the awaited event |
| Current fact | latest dated workflow output |
| Journal entry | workflow output history |
| Persona mandate | rights on workflows, tools and inputs |
| Coordinator (did both talking and dispatching) | Coordinator (conversation) + Dispatcher (deterministic) |

## Annex A: technical leads, not decided

Status: **historical**. Leads studied on 2026-12-02, before the technical specification. What was chosen:
Monty for N1 ([ADR 0021](../adr/0021-n1-worker-monty-supervised-process.md)), SQLite
([ADR 0018](../adr/0018-assistant-sqlite-storage.md)), Jev through InstinctFlow for decisions, Rust for
the core. N2 is not decided. The invoice runtime named below no longer exists.

- **N1 sandbox**: Monty (a Python subset interpreter written in Rust: no file, network or
  environment access unless the host grants it; fast start; resource limits) was the owner's
  preferred lead; CPython in a subprocess without network or files is the studied fallback; JS
  engines and Wasm runtimes were also surveyed.
- **N2 extensions**: CPython in a confined process; transport through the harness's existing MCP
  client (it already starts tool servers as child processes and scopes which tools a persona may
  use); Wasm components as an alternative. The harness gives child processes an empty environment
  and their own process group, which is not an isolation boundary by itself.
- **Storage**: SQLite, as the current assistant uses.
- **Decision model**: Jev through InstinctFlow, as WithNav's permission flow uses.
- **Core**: Rust, the language of the current codebase.
- **Existing code worth reusing**: the current invoice runtime's owner grants (only an authenticated
  owner action can approve) and exact version grants (an approval covers one exact set of
  definitions); its edit replay (runs a candidate definition on recorded facts in an isolated
  database); browser pairing (base for one-time secret links); persona hosts (one service per
  persona); the harness bus's delivery of a message as the next turn of a session (base for
  delivering a workflow result to a waiting persona).
