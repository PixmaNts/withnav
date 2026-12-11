# Assistant engine specification

Status: **Proposed**, 2026-12-02. Decision record: [ADR 0017](../adr/0017-assistant-generic-engine.md).
Board: ExcaliDash "WithNav Assistant" (owner's working diagram).

This document specifies the engine behind the personal assistant (`crates/assistant`): how
outside events, workflows, personas, tools, rights and storage fit together so that any life-admin
domain (bills, calendar, reminders, watches, homelab, journaling...) is added as configuration and
reviewed code at the right trust level, not as new engine code. It states **what the product
needs**; how to build it (languages, database, sandbox, API formats, crate layout) is the job of
the technical specification ([section 12](#12-technical-specification-workstreams)). Technologies
already studied are listed as leads, not decisions, in [Annex A](#annex-a-technical-leads-not-decided).

It replaces the invoice-only runtime described at the top of `crates/assistant/src/workflow/mod.rs`,
and supersedes parts of the vocabulary in [ASSISTANT.md](../design/ASSISTANT.md) (see
[Vocabulary changes](#vocabulary-changes)).

Product principles carried over: assist, don't replace; reduce mental load; no nagging; one
question is answered once on any surface; suggestions expire silently; ask when ambiguous; a
one-off approval is rechecked against current state. One owner, self-hosted.

## 1. Overview

```mermaid
flowchart LR
    subgraph IN["Inputs (one API)"]
        mail[Mail]
        hook[Webhook]
        clock[Clock]
        ext["N2 source"]
    end
    adapt["N1 adapter<br/>(sandbox)"]
    debunk{"Injection<br/>filter"}
    env["Event envelope<br/>admitted once"]
    route["Routing<br/>(subscriptions)"]
    wf["Workflows<br/>(quick tool calls)"]
    guard["Guard<br/>(core)"]
    act["Actuators<br/>mail, Telegram, tools"]
    kanban[("Kanban<br/>tasks, waiting")]
    disp["Dispatcher<br/>(deterministic)"]
    personas["Personas"]
    coord["Coordinator"]
    owner(("Owner"))

    IN --> adapt --> debunk
    debunk -- clean --> env --> route --> wf
    debunk -- suspect --> review["Rejected,<br/>owner review"]
    wf --> guard --> act
    wf -- "creates / updates task" --> kanban --> disp --> personas
    personas -- "call (execute right)" --> wf
    personas --> guard
    owner <-- "web app, General" --> coord
    owner <-- "persona topic" --> personas
    coord -- "card, then change" --> wf
```

- **Inputs** produce events. Every input is the same API.
- **Workflows** are tools composed of tools. They start on an event or when a persona calls them,
  and they answer quickly, like a tool call.
- **The kanban** is the shared task board between the owner and the personas. It holds everything
  that lasts (an invoice waiting for its receipt) and is the single background mechanism that
  wakes a persona.
- **Personas** are agents with a role, tools, skills, an environment and memory.
- **The guard** (core code) checks every effect. **Actuators** are the tools that act.

## 2. Actions, code levels and duration

### 2.1 Action types

| Type | Meaning |
| --- | --- |
| Programmed | if/else, loops, mapping: deterministic |
| Decision | a small decision model gives a short bounded answer |
| LLM call | a fixed prompt, no persona; may use a small, specific toolset declared by the workflow, with a limited number of turns and an explicit budget |
| Agent | a persona works with its tools and skills |

An LLM call differs from an agent by what it carries, not by having tools: an LLM call has no
persona, memory or skills, and its tools, turn limit and budget are fixed in the workflow
definition; an agent brings the persona's identity, memory and toolset.

### 2.2 Code levels

How much power code has, and how much trust it needs:

| Level | What | Requirements | Written by / activated by |
| --- | --- | --- | --- |
| N0 | Expressions: conditions, filters | pure: no access to anything but its inputs | coordinator, on owner request |
| N1 | Data-shaping code: format, (de)serialize, adapt, combine | sandboxed: no network, no files, no environment; fast start; bounded time, memory and output | coordinator, on owner request |
| N2 | Extensions written against the WithNav API: declare an input, declare a tool | isolated process: no access outside its folder, network only to declared domains through the broker; every effect through the guard | coordinator, on owner request; **created and updated only in the web app**; run-time commands reviewed by the decision model |
| N3 | Core engine: guard, storage, dispatcher | in the engine | the developers, reviewed and tested |

N2 carries the highest risk.

**N1 limits.** Defaults: 1 s of computation, 64 MB of memory, 1 MB of output, adjustable per node
within a global ceiling. On overrun the node fails without retry, the workflow takes its failure
branch, and the failure shows in the run history.

### 2.3 Duration

**A workflow is a tool call: it answers quickly.** Target: a few minutes of execution at most
(about 3 minutes, configurable). A run may wait for a card until its deadline, including overnight
during quiet hours. Other long waits (an invoice receipt, a deadline in two weeks)
is a **kanban task**, not a running workflow (4.4).

## 3. Inputs and events

### 3.1 One API

Mail, webhooks, Telegram (external sources), the clock, the kanban and custom sources are all
emitters at one admission boundary. Provider ingress can use its own adapter; the envelope is
normalized before admission. Thunderbird mail is filtered and clean fields extracted locally;
reconciliation is best effort. A new source is either an N1 mapping of data already received,
or an N2 extension that fetches from the outside.

### 3.2 Event envelope

| Field | Meaning |
| --- | --- |
| source | the input instance that emitted it (authenticated) |
| id | unique within the source; deduplication key |
| kind@version | the declared event kind and schema version |
| occurred / received | when it happened, when it was admitted |
| trust | assigned from the authenticated channel, never from the payload |
| payload | validated against the kind's schema |
| evidence | a reference to the original (e.g. the mail's id in the mail client) |

An event is admitted once per source and id. The same id with different content is a conflict,
not a new event.

### 3.3 Source health

Each source reports, per check, **checked** or **couldn't check** (with the last success). A failed
source is never read as "nothing new". Source health is separate from events.

### 3.4 Injection filter on mail

Mail goes through a decision model ("debunk") that detects prompt-injection attempts. **A suspected
mail is rejected**: no workflow runs on it, and the owner reviews it later in the web app. If the
decision model is too strict, a second filter (an LLM call with no tools) may be added.

### 3.5 Time

- A **clock** input emits scheduled events (cron-like).
- Workflows have a **schedule an event at a date** action. A reminder is a scheduled event.
- **Catch-up after downtime**: by default, all missed occurrences of one scheduled event produce a
  **single** run when the assistant comes back (the 08:00 digest missed while the host was off from
  06:00 to 10:00 runs once at 10:00). Each scheduled event may choose "catch up every occurrence" or
  "skip" instead.
- **Time zone**: Europe/Paris by default, configurable in settings. Schedules are in local time;
  daylight-saving changes are handled (a 02:30 event on a day where 02:30 does not exist runs at
  03:00).

### 3.6 Owner messages

The owner's free messages are not workflow events. In a Telegram topic they go to that topic's
persona; in General and in the web app they go to the coordinator. The persona calls a workflow if
needed (free text needs an LLM to be shaped). The "Telegram" input is for external sources only.

## 4. Workflows

### 4.1 A workflow is a tool

A workflow is a tool composed of tools: if/else, loops, decision, LLM call, agent, N1 transform,
actuators, kanban task updates and calls to other workflows. It is started:

- **by an event** from an input it is subscribed to; or
- **by a persona** holding the execute right.

It can be executed by 0, 1 or N personas (0 = event only). Every workflow has a **linked
persona**, set when the owner creates it with the coordinator: its voice (topic) and the persona
woken by its notifications.

Example (owner, 2026-12-02): a mail saying "Rdv confirmé" → workflow **Agenda** (event) → creates a
kanban task for persona **Chronos** ("a new event was received") → Chronos calls workflow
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

A definition is a **graph of nodes** stored as data. Node types:

| Node | Purpose |
| --- | --- |
| condition / branch | N0 expression |
| loop | bounded iteration over a list |
| transform | N1 code |
| decide | decision model, bounded answer, explicit "unsure" outcome |
| llm | LLM call with a fixed prompt, a declared output schema and optionally a bounded toolset: specific tools declared in the node, max turns, budget (tokens or cost, time) |
| agent | a persona with a goal, the tools declared in this node and a budget |
| tool | call an actuator or an N2 tool |
| call workflow | call another workflow, get its outputs |
| task | create, update or close a kanban task (including tasks in "waiting") |
| schedule | emit an event at a date |
| ask authorization | authorization request: context, request, up to 4 options; pauses the run until answer or deadline |
| output | write a declared output |

The concrete syntax is decided in the technical specification. The coordinator writes definitions
during the conversation with the owner.

### 4.3 Declarations and outputs

Each workflow declares: its linked inputs, its **output schema**, the actuators it uses, its
sensitivity and, for each model step, the model to use. **Sensitivity is decided by the owner at
creation**, and the model choice follows from it.

How an output schema evolves:

- **Adding an optional field** is always allowed.
- **Removing, renaming or retyping a field** is a breaking change: its authorization request lists
  the workflows and personas that read this output.
- Past outputs keep the schema version they were written with.
- The **latest output** is the one whose triggering event is the most recent, not the one that
  finished last.

### 4.4 Long waits live in the kanban

A workflow never waits for an outside event. A follow-up that lasts is a kanban task in the
**waiting** state (6.1), describing what it waits for. A workflow started by the awaited event looks
for the matching waiting task and updates it.

Example (owner, 2026-12-02), simplified:

1. An invoice mail arrives → workflow **New invoice** creates a task "EDF invoice, €82, due 15/01",
   assigned to the owner, state **waiting** (for the payment receipt).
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

A persona calls a workflow either **synchronously** (only the calling task session waits until
the run ends, including during cards) or **in the background** (the run is attached to a kanban task, created if
needed, and the result wakes the persona through that task); the agent chooses. A workflow that
exceeds its execution limit is a stuck run for the watchdog (6.4).

### 4.5 Restart

When the assistant restarts in the middle of a run:

- The result of each node is saved before the next node starts.
- A node interrupted **before** anything left the assistant (no message sent, no outside call) is
  run again.
- A node interrupted **after** an outside effect started gets the "unknown outcome" treatment
  (6.5): never resent automatically.
- A finished LLM call or decision is not called again: its saved result is reused.
- An interrupted **agent** (in a workflow or on a kanban task) restarts automatically in a new
  session **only if it had produced no effect yet**. Otherwise its task becomes **blocked:
  interrupted** and the coordinator decides (6.4). The new session receives the list of effects
  already done; the cut-off LLM conversation is not resumed.

### 4.6 Fan-out

An event that matches several workflows runs all of them, independently. Each consumes the event
once; one's failure does not block the others. If two workflows both send a message for the same
event, two messages go out; this is accepted (to revisit if it happens in practice).

### 4.7 Modification

**A workflow can be modified only when no instance of it is running.** The coordinator has a tool
to **disable a workflow and wait for its runs to end**: a disabled workflow starts no new run (events
that arrive meanwhile are kept and run on the new version once it is re-enabled), the running ones
finish (within the duration limits of 2.3), then it can be modified and re-enabled.
Cancelling running instances instead is proposed only with the owner's agreement. There is no
running on several versions at once.

A modification itself follows this order: the card is approved → the workflow **drains** (new
events are kept aside, running instances finish) → the new version becomes active and the kept
events run on it. The card deadline limits approval, not how long approved work takes to drain.
A refused or expired card changes nothing: the workflow keeps running on its
current version.

### 4.8 Writes

A workflow does what its definition says, including writes with external effects (a workflow built
to send a mail sends it): its purpose was reviewed when it was created. The fixed floor (7.4)
always applies. Where the owner wants a checkpoint, the definition uses an **ask authorization**
node. Payments are a special case, not designed yet.

### 4.9 Validation

How a new workflow is validated before activation is chosen per workflow. The typical option is a
simulation on recent real events of its inputs, with fake actuators: "here is what it would have
done".

## 5. Personas

### 5.1 Built-in personas

- **Coordinator**: the conversation with the owner (web app and Telegram General). It can do
  everything (create and delete workflows, personas and inputs; grant rights; write N1 and N2
  code) **only on the owner's request**, made in the web app or on Telegram. It never takes
  initiative. Every structural change it prepares (create, modify or delete a workflow, persona or
  input; a right; a secret; N2 code) is applied only after an authorization request showing the
  exact change (6.3). It has a transverse read view (definitions, memories); this read view is an
  explicit exception to the per-persona folder rule of 7.4.
- **Requests from other personas** (a task asking for help, an incident from the watchdog) are
  never structural: the coordinator resolves them only through **existing workflows and its
  incident tools** (notify the owner, disable a workflow and wait for its runs to end, cancel a
  run, pause a persona, relaunch an agent, or call a workflow such as "restart service X"). Any
  structural fix goes back to the owner.
- **Dispatcher**: **deterministic code, not a model**. Triggered by kanban changes, it delivers
  each task to its assignee after checking the assignee's rights; a task without an assignee, or
  whose assignee lacks the rights, goes to the coordinator. It holds no rights of its own and
  cannot be prompted.

The system starts with these two personas only. All others are created with the coordinator.

### 5.2 A persona

A persona has a role, a configurable toolset (inputs granted to it, base tools such as read,
write, grep, fetch, edit, MCP servers, workflows), a set of skills, and an environment. Tools are
granted case by case, like any right (a structural change with its card); `fetch` or an MCP server
is not given by default and gets no special treatment beyond that. Its environment:

- a **private folder**: its working root. Outside it, a persona reads or writes only in the
  owner's own conversation, and only what the owner's permission card (or a rule the owner made)
  allows; a write is allowed once per card, never as a lasting rule. A session the owner takes no
  part in (a task) never leaves the folder. The fixed floor (section 7.4) is refused everywhere,
  without a card;
- a **private key-value store**;
- a **long memory** in that space, through a skill or files such as `soul.md` / `memory.md`. The
  coordinator can read it; another persona cannot.

A persona is woken by a kanban task (from a workflow, the dispatcher or the owner) or by the
owner's message in its topic. **Each task runs in its own session, and the conversation with the
owner in the topic is a separate session**: a persona waiting on a workflow is never muted.
Coherence across sessions comes from the persona's memory, not from one endless session. A persona
never modifies a workflow: asked to, it creates a kanban task for the coordinator, who answers in
General.

**Daily budget.** Each persona has a daily budget in model cost and a maximum number of tasks per
hour, set in settings. When it is exceeded, the persona is paused and the coordinator tells the
owner. This catches runaway behaviour of any origin (a loop of tasks between personas, a bug)
without tracking task chains; finer limits can come later if usage shows the need.

### 5.3 Telegram topics

One topic belongs to one persona (a persona need not have a topic). A message in a topic goes to
that persona; General goes to the coordinator.

## 6. Kanban, waking and incidents

### 6.1 The shared kanban

One board shared by the owner and the personas. The owner sees it in the web app, adds tasks for a
persona, and personas can assign tasks to the owner ("pay EDF, €82", with the mail as evidence). A
task records creator, assignee, state, data, result and evidence. **The kanban task is the
follow-up item**: there is no separate work item type.

Task states and who moves them:

| From → to | Who |
| --- | --- |
| to do → running | the dispatcher only, when it delivers the task |
| running → done / failure / blocked / waiting | the assignee |
| waiting → done / to do | a workflow or persona that receives what the task waits for |
| blocked → to do | automatic when the recorded reason clears (an answer, another task done) |
| failure → to do | the owner or the coordinator (relaunch) |
| any → cancelled | the owner or the task's creator |
| any → any except running | the owner |

- **Waiting**: the task waits for something outside the assistant's control and that is expected
  (a receipt, a date). Nothing is wrong.
- **Blocked**: something prevents progress and someone must act (an unanswered question, an
  interruption). It always carries a reason.

```mermaid
stateDiagram-v2
    [*] --> ToDo: created
    ToDo --> Running: dispatcher delivers
    Running --> Done
    Running --> Failure
    Running --> Blocked: reason recorded
    Running --> Waiting: expected outside event
    Waiting --> Done: awaited event handled
    Waiting --> ToDo: needs more work
    Blocked --> ToDo: reason cleared
    Failure --> ToDo: owner or coordinator relaunches
    ToDo --> Cancelled
    Running --> Cancelled
    Waiting --> Cancelled
    Blocked --> Cancelled
    Done --> [*]
    Cancelled --> [*]
```

**No double processing.** When the dispatcher delivers a task it takes a lock with an expiry, which
the working session renews while it works. If the lock expires (the session crashed or hangs), the
task becomes **blocked: interrupted**, not "to do" again, because it may already have produced
effects; the coordinator is woken (4.5, 6.4).

**Suggestions** are tasks of type suggestion: assigned to the owner, with an expiry date, cancelled
silently at expiry; the daily digest lists the open ones.

### 6.2 Waking

The kanban is the **single background wake mechanism**: a workflow, the watchdog or another
persona wakes a persona by creating a task assigned to it; the dispatcher delivers it. This makes
every wake visible, resumable after a restart and retryable. The owner's own messages (web app,
Telegram topic) are a separate, authenticated entry point and reach the persona directly.

```mermaid
flowchart LR
    wf["Workflow"] -- "task for persona" --> kanban[("Kanban")]
    other["Another persona"] -- "task" --> kanban
    watchdog["Watchdog"] -- "incident task" --> kanban
    ownerweb(("Owner")) -- "task" --> kanban
    kanban --> disp["Dispatcher (deterministic)<br/>checks assignee rights"]
    disp -- "rights OK" --> session["New persona session<br/>(one per task)"]
    disp -- "no assignee / no rights" --> coord["Coordinator"]
    owner(("Owner")) -- "topic message<br/>(direct, separate session)" --> chat["Persona conversation"]
    session -. "shared memory" .- chat
```

### 6.3 Authorization requests ("cards")

A **card** is an authorization request: a message (Telegram, mirrored in the web app) with the
context, the request and up to 4 option buttons. It is answered once, on either surface.

- **Every structural change** (workflow, persona, input, right, secret, N2 code) goes through a
  card showing the exact change. A free-text "yes" in a chat is never enough (defence against
  injected instructions).
- **A card is bound to the exact change it shows.** Example: the card shows "workflow Invoices:
  adds a mail to the accountant"; before the owner answers, the draft gains a second recipient. The
  owner's "Yes" must not approve a version they did not see, so the old card is withdrawn and a new
  one is sent. A "Yes" applies once.
- **No answer by the deadline counts as a refusal**, not a permanent one: the request can be asked
  again later. The definition says what the run does on refusal; by default, no effect.

```mermaid
stateDiagram-v2
    [*] --> Pending: card sent (Telegram + web app)
    Pending --> Approved: owner picks an option
    Pending --> Refused: owner refuses
    Pending --> Expired: no answer within 1 h
    Pending --> Withdrawn: run cancelled or change edited
    Expired --> Refused: treated as refusal
    Approved --> [*]: change or effect applied once
    Refused --> [*]: refusal branch (default no effect), may be asked again later
    Withdrawn --> [*]
```

### 6.4 Watchdog

A stuck run (over its execution limit) or an interrupted task wakes the **coordinator** through a
kanban task. It judges with its incident tools only (5.1): cancel the run, relaunch the agent or
not, pause a persona, and above all tell the owner on Telegram. If the owner does not answer
quickly, things wait. A workflow whose runs fail or time out three times in a row (cancellations
and outside outages excluded) becomes **invalid**; personas can then
only stack tasks for it in the kanban until the coordinator and the owner repair it. The
coordinator's behaviour on incidents is defined by skills.

### 6.5 Unknown outcomes

An effect whose outcome is unknown (e.g. power cut during a mail send) is never resent
automatically. The coordinator is woken and tells the owner once, with context; the owner decides.

## 7. Rights, secrets and the guard

### 7.1 Inputs and workflows

When the owner builds a workflow on an input, the workflow gets read access to that input. The link
is a stored right (input → workflow). A persona reads an input directly only if the owner granted
it that input.

### 7.2 Rights on a workflow

| Right | Holder |
| --- | --- |
| execute (implies read outputs) | personas granted it |
| read outputs | personas granted it |
| read definition (nodes, conditions, decision questions, prompts) | coordinator |
| modify / delete | coordinator |

```mermaid
flowchart LR
    input[("Input<br/>e.g. mailbox")]
    wf["Workflow<br/>(declared outputs)"]
    out[("Outputs<br/>+ history")]
    persona["Persona"]
    coord["Coordinator"]

    input -- "read (linked)" --> wf
    wf --> out
    persona -- "execute" --> wf
    persona -- "read outputs" --> out
    persona -. "no access" .-x input
    coord -- "read definition,<br/>modify / delete (with card)" --> wf
```

**Executing a workflow never grants access to its inputs.** The executor sees only the declared
outputs. Otherwise a model could bypass the workflow and read raw data directly. A **current fact**
("backup OK at 07:00") is a workflow's latest output with its date; its freshness is the output's
age. The **journal** (meals, mood, prices) is a workflow's output history, kept as long as the
workflow declares.

**Whose rights act.** A workflow acts with **its own rights**, those the owner validated when it
was created, whether an event or a persona started it; the persona only needs the execute right.
When a persona calls a tool directly, it acts with its own rights. An agent node inside a workflow
can use only the tools declared in that node.

Temporary rights expire at a date or at the end of a given task, chosen when granted; never
silently extended.

### 7.3 Guard rule

An effect passes only if:

1. the actor holds the right on the tool or workflow (inside a workflow: the workflow's own
   rights; outside: the persona's rights);
2. inside a workflow, the workflow declares that actuator;
3. none of these rights is revoked;
4. the fixed floor is respected;

all checked **at the moment of the effect**, against current state. Each effect ends as sent,
failed or unknown.

```mermaid
flowchart TD
    effect["Effect requested"] --> r1{"Actor holds the right?<br/>(workflow or persona)"}
    r1 -- no --> deny["Refused"]
    r1 -- yes --> r2{"Inside a workflow:<br/>actuator declared?"}
    r2 -- no --> deny
    r2 -- yes --> r3{"Any right revoked?"}
    r3 -- yes --> deny
    r3 -- no --> r4{"Fixed floor respected?"}
    r4 -- no --> deny
    r4 -- yes --> send["Effect recorded, then sent"]
    send --> sent["Sent"]
    send --> failed["Failed"]
    send --> unknown["Unknown:<br/>never resent,<br/>owner told once"]
```

Deletions are **idempotent by end state**: if two workflows end with "delete the original mail",
the second delete reports success ("already deleted"), not an error.

### 7.4 Fixed floor

Whatever the rights, no workflow or persona can: use sudo or switch user; read or write outside
its folder, except in the owner's conversation with the owner's per-call approval (section 5.2);
reach the assistant's database, configuration (persona definitions and skills included), secret
store or a credential except through the provided tools, whatever path or link names them; open network from an N2 extension except to its declared domains; modify N3 code.

### 7.5 Secrets

- **No model ever sees a secret value.** Agents and workflows handle a name
  (`secret:github_token`); the engine injects the value when calling the tool or connector; logs
  and traces mask it.
- **Entry**: in a paired browser, inline in the web app or through a one-time link the
  coordinator sends from Telegram. Never a value in a chat. Stored
  encrypted.
- **Scope**: one persona, one workflow or one connector; never global.
- **Model provider keys** live in the assistant vault and go only to trusted provider transport
  for request authentication. Persona MCP is HTTP only and gets no vault secrets initially.
- **Lifetime**: a date, the end of a task, or permanent. The coordinator warns once before a
  provider-side expiry (e.g. an OAuth token).
- **Vault key**: kept outside the database. If it is missing at startup, the assistant starts
  anyway, everything that needs a secret is paused and the owner is told. If it is lost, the
  secrets are lost and the owner enters them again; there is no recovery key (it would be a second
  way in). A database backup without the key reveals no secret.

## 8. N2 extensions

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

What the engine must keep (the storage technology is chosen in the technical specification):

| Store | Holds |
| --- | --- |
| Events | admitted events (once per source and id); rejected suspects for review |
| Kanban | tasks (follow-up items, including waiting ones), suggestions with expiry |
| Workflow outputs | outputs with dates and schema version: latest = current fact, history = journal |
| Scheduled events | clock and reminders |
| Private spaces | per persona or workflow: folder, key-value, memory |
| Definitions | workflows, personas, inputs, N2 extensions |
| Runs and history | runs, saved node results, traces |
| Rights and secrets | links, grants, expiries, revocations; encrypted secret vault |
| Effects | each outside effect and its outcome: sent, failed, unknown |

Retention: event contents and run traces are kept 30 days; after that only the evidence reference
remains. Workflows marked sensitive at creation may set shorter retention or keep no contents.

**Mail is never copied into the assistant.** Mails stay in the mailbox, reachable through the mail
connector; an event keeps only the mail's reference and the extracted fields. Deleting mail is
expected to be a main activity, so a reference may stop resolving: workflows rely on extracted
fields and outputs, never on re-reading an old mail.

## 10. Surfaces

### 10.1 Telegram

Topics per persona, General for the coordinator, cards with buttons. A digest (starting point: a
scheduled coordinator workflow, e.g. every morning) summarizes activity and open suggestions. Quiet
hours (e.g. 22:00–08:00): non-urgent messages go out silently; urgent cards notify. A card
gets an absolute deadline at creation: one hour later, except a non-urgent card created during
quiet hours expires one hour after quiet hours end. Delivery and opening the card do not reset
that deadline. This may later move to a dedicated persona.

### 10.2 Web app

1. Direct conversation with the coordinator.
2. Kanban.
3. Workflows: graph, rights, simulations, run history (path, decisions, outputs, effects).
4. Personas: tools, rights, memory, budget.
5. Inputs and their health.
6. Secret entry pages and N2 extension creation pages (declarations, diff, tests, authorizations).
7. Rejected and unreadable mail references, sanitized reasons and limited header previews, for
   review or dismissal only. No raw mail is stored and review never admits or replays it.
8. Settings for the deployer (models, providers, API keys, budgets, time zone, appearance...).

Later (after the first version): a workflow may ship its **own web UI**, so the interface grows
without designing everything upfront.

## 11. User stories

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

The next phase answers **how**. Each workstream is decided on the product needs above, not on a
preferred technology; each produces its own diagrams, documents and, where a choice is made, an
ADR.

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

- Payments (special case, to design).
- More than one owner.
- Workflow-provided web UIs (after the first version).
- A dedicated digest persona (possible later).

## Vocabulary changes

Relative to [ASSISTANT.md](../design/ASSISTANT.md):

| Earlier term | Now |
| --- | --- |
| Work item | kanban task |
| Decision | authorization request ("card") or a question |
| Reminder | scheduled event |
| Watch | a workflow on the clock input plus its configuration |
| Long-running workflow waiting for an event | kanban task in "waiting" plus a workflow on the awaited event |
| Current fact | latest dated workflow output |
| Journal entry | workflow output history |
| Persona mandate | rights on workflows, tools and inputs |
| Coordinator (did both talking and dispatching) | Coordinator (conversation) + Dispatcher (deterministic) |

## Annex A: technical leads, not decided

Studied during the product phase; inputs to the technical specification, not choices. Studies:
`.scratch/personal-assistant/engine-prior-art.md`, `code-executor-research.md`,
`engine-review-*.md`, `spec-review-*.md` (local, not versioned).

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
