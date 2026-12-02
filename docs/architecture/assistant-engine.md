# Assistant engine specification

Status: **Proposed**, 2026-12-02. Decision record: [ADR 0017](../adr/0017-assistant-generic-engine.md).
Board: ExcaliDash "WithNav Assistant" (owner's working diagram).

This document specifies the engine behind the personal assistant (`crates/assistant`): how
outside events, workflows, personas, tools, rights and storage fit together so that any life-admin
domain (bills, calendar, reminders, watches, homelab, journaling...) is added as configuration and
reviewed code at the right trust level, not as new engine Rust. It is a specification, not an
implementation plan. It replaces the invoice-only runtime described at the top of
`crates/assistant/src/workflow/mod.rs`, and supersedes parts of the vocabulary in
[ASSISTANT.md](../design/ASSISTANT.md) (see [Vocabulary changes](#vocabulary-changes)).

Product principles carried over: assist, don't replace; reduce mental load; no nagging; one
question is answered once on any surface; suggestions expire silently; ask when ambiguous; a
one-off approval is rechecked against current state. One owner, self-hosted, SQLite.

## 1. Overview

```mermaid
flowchart LR
    subgraph IN["Inputs (one API)"]
        mail[Mail]
        hook[Webhook]
        clock[Clock]
        ext["N2 source"]
    end
    adapt["N1 adapter<br/>(Monty)"]
    debunk{"Injection<br/>filter"}
    env["Event envelope<br/>admitted once"]
    route["Routing<br/>(subscriptions)"]
    wf["Workflows"]
    guard["Guard (Rust)<br/>+ outbox"]
    act["Actuators<br/>mail, Telegram, tools"]
    kanban[("Kanban")]
    disp["Dispatcher<br/>(Rust)"]
    personas["Personas"]
    coord["Coordinator"]
    owner(("Owner"))

    IN --> adapt --> debunk
    debunk -- clean --> env --> route --> wf
    debunk -- suspect --> review["Rejected,<br/>owner review"]
    wf --> guard --> act
    wf -- "creates task" --> kanban --> disp --> personas
    personas -- "call (execute right)" --> wf
    personas --> guard
    owner <-- "web app, General" --> coord
    owner <-- "persona topic" --> personas
    coord -- "card, then change" --> wf
```

- **Inputs** produce events. Every input is the same API.
- **Workflows** are tools composed of tools. They start on an event or when a persona calls them.
- **Personas** are agents with a role, tools, skills, an environment and memory.
- **The guard** (core Rust) checks every effect. **Actuators** are the tools that act.
- **The kanban** is the shared task board between the owner and the personas, and the single
  background mechanism that wakes a persona.

## 2. Two independent axes

**Action type** (what kind of step):

| Type | Meaning |
| --- | --- |
| Programmed | if/else, loops, mapping: deterministic |
| Decision | a decision model (Jev via InstinctFlow) gives a short bounded answer |
| LLM call | a fixed prompt, no persona; may use a small, specific toolset declared by the workflow, with a limited number of turns and an explicit budget |
| Agent | a persona works with its tools and skills |

An LLM call differs from an agent by what it carries, not by having tools: an LLM call has no
persona, memory or skills, and its tools, turn limit and budget are fixed in the workflow
definition; an agent brings the persona's identity, memory and toolset.

**Code level** (how much power code has, and how much trust it needs):

| Level | What | Runs | Written by / activated by |
| --- | --- | --- | --- |
| N0 | Expressions: conditions, filters | engine, pure, no access | coordinator, on owner request |
| N1 | Sandboxed Python for data shaping: format, (de)serialize, adapt, combine | **Monty** (Python subset interpreter in Rust): no network, no files, no env, resource limits | coordinator, on owner request |
| N2 | Extensions written against the WithNav API: declare an input, declare a tool | CPython in an isolated process; network only to declared domains | coordinator, on owner request; **created only in the web app**; run-time calls reviewed by the decision model |
| N3 | Core Rust: engine, guard, storage | in process | the developers, reviewed and tested |

N2 carries the highest risk. If Monty proves too limited for N1, the fallback is CPython in a
subprocess with no network and no files.

## 3. Inputs and events

### 3.1 One API

Mail, webhooks, Telegram (external sources), the clock, the kanban and custom sources are all
emitters on one input API. A new source is either an N1 mapping of data already received, or an N2
extension that fetches from the outside.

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

Mail goes through a decision flow ("debunk") that detects prompt-injection attempts. **A suspected
mail is rejected**: no workflow runs on it, and the owner reviews it later in the web app. If the
decision model is too strict, a second filter (an LLM call with no tools) may be added.

### 3.5 Time

- A **clock** input emits scheduled events (cron-like).
- Workflows have a **schedule an event at a date** action. A reminder is a scheduled event.

### 3.6 Owner messages

The owner's free messages are not workflow events. In a Telegram topic they go to that topic's
persona; in General and in the web app they go to the coordinator. The persona calls a workflow if
needed (free text needs an LLM to be shaped). The "Telegram" input is for external sources only.

## 4. Workflows

### 4.1 A workflow is a tool

A workflow is a tool composed of tools: if/else, loops, decision, LLM call, agent, N1 transform,
actuators, and calls to other workflows. It is started:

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
| transform | N1 Monty code |
| decide | decision model, bounded answer, explicit "unsure" outcome |
| llm | LLM call with a fixed prompt, a declared output schema and optionally a bounded toolset: specific tools declared in the node, max turns, budget (tokens or cost, time) |
| agent | a persona with a goal, the workflow's declared tools and a budget |
| tool | call an actuator or an N2 tool |
| call workflow | call another workflow, wait for its outputs |
| wait | wait for an event: kind, N0 condition on its fields, max delay |
| schedule | emit an event at a date |
| ask authorization | Telegram validation: context, request, up to 4 options |
| output | write a declared output |

The concrete syntax (YAML, TOML, a DSL) is decided at implementation time. The coordinator writes
definitions during the conversation with the owner.

### 4.3 Declarations

Each workflow declares: its linked inputs, its **output schema**, the actuators it uses, its
sensitivity and, for each model step, the model to use. **Sensitivity is decided by the owner at
creation**, and the model choice follows from it.

### 4.4 Waiting

- A wait names the awaited event kind, an N0 condition on its fields (e.g. reference = the
  invoice's) and a maximum delay. It considers only events admitted **after the trigger of its own
  run**, including those admitted before the wait node itself was reached, so a matching event is
  never missed and an older one (last month's receipt) never matches. When several events match a
  condition that names no precise identifier, the run asks the owner.
- Waits survive restarts: the engine persists them with the run.
- A persona that calls a workflow waits for it like an agent waits for an answer: there is no
  artificial timeout. Stuck runs are the watchdog's job (6.4).

### 4.5 Fan-out

An event that matches several workflows runs all of them, independently. Each consumes the event
once; one's failure does not block the others.

### 4.6 Modification

**A workflow can be modified only when no instance of it is running.** The coordinator has a tool
to **disable a workflow and wait for its runs to end**: a disabled workflow starts no new run, the
running ones finish, then it can be modified and re-enabled. Cancelling waiting runs instead is
proposed only with the owner's agreement. There is no running on several versions at once.
Recommendation: a workflow that would wait for weeks (e.g. an invoice waiting for its receipt)
keeps that follow-up in a kanban task closed by a separate workflow, so its runs stay short.

### 4.7 Writes

A workflow does what its definition says, including writes with external effects (a workflow built
to send a mail sends it): its purpose was reviewed when it was created. The fixed floor (7.4)
always applies. Where the owner wants a checkpoint, the definition uses an **ask authorization**
node. Payments are a special case, not designed yet.

### 4.8 Validation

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
- **Dispatcher**: **deterministic Rust code**, not a model. Triggered by kanban changes, it
  delivers each task to its assignee after checking the assignee's rights; a task without an
  assignee, or whose assignee lacks the rights, goes to the coordinator. It holds no rights of its
  own and cannot be prompted.

The system starts with these two personas only. All others are created with the coordinator.

### 5.2 A persona

A persona has a role, a configurable toolset (inputs granted to it, base tools such as read,
write, grep, fetch, edit, MCP servers, workflows), a set of skills, and an environment. Tools are
granted case by case, like any right (a structural change with its card); `fetch` or an MCP server
is not given by default and gets no special treatment beyond that:

- a **private folder**: no read or write outside it;
- a **private key-value store**;
- a **long memory** in that space, through a skill or files such as `soul.md` / `memory.md`. The
  coordinator can read it; another persona cannot.

A persona is woken by a kanban task (from a workflow, the dispatcher or the owner) or by the
owner's message in its topic. **Each task runs in its own session, and the conversation with the
owner in the topic is a separate session**: a persona waiting on a workflow is never muted.
Coherence across sessions comes from the persona's memory, not from one endless session. A persona never modifies a workflow: asked to, it creates a kanban
task for the coordinator, who answers in General.

### 5.3 Telegram topics

One topic belongs to one persona (a persona need not have a topic). A message in a topic goes to
that persona; General goes to the coordinator.

## 6. Kanban, waking and incidents

### 6.1 The shared kanban

One board shared by the owner and the personas. The owner sees it in the web app, adds tasks for a
persona, and personas can assign tasks to the owner ("pay EDF, €82", with the mail as evidence). A
task records creator, assignee, status, data, result and evidence. **The kanban task is the
follow-up item**: there is no separate work item type.

Task types include **suggestion**: assigned to the owner, with an expiry date, disappearing
silently at expiry; the daily digest lists the open ones.

Loop limits: a maximum sub-task depth, a budget per chain, and no reassignment back to the sender
without going through the owner.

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
    kanban --> disp["Dispatcher (Rust)<br/>checks assignee rights"]
    disp -- "rights OK" --> session["New persona session<br/>(one per task)"]
    disp -- "no assignee / no rights" --> coord["Coordinator"]
    owner(("Owner")) -- "topic message<br/>(direct, separate session)" --> chat["Persona conversation"]
    session -. "shared memory" .- chat
```

### 6.3 Authorization requests

A primitive available to workflows and personas: a Telegram message with context, the request and
up to 4 options, answered once on any surface (Telegram or web app). **Every structural change
(workflow, persona, input, right, secret, N2 code) goes through an authorization request showing
the exact change**; a free-text "yes" in a chat is never enough (defence against injected
instructions).

**No answer within one hour counts as a refusal**, not a permanent one: the request can be asked
again later. The definition says what the run does on refusal; by default, no effect.

```mermaid
stateDiagram-v2
    [*] --> Pending: card sent (Telegram + web app)
    Pending --> Approved: owner picks an option
    Pending --> Refused: owner refuses
    Pending --> Expired: no answer within 1 h
    Pending --> Withdrawn: run cancelled
    Expired --> Refused: treated as refusal
    Approved --> [*]: change or effect applied once
    Refused --> [*]: refusal branch (default no effect), may be asked again later
    Withdrawn --> [*]
```

### 6.4 Watchdog

A stuck run wakes the **coordinator** through a kanban task. It judges with its incident tools
only (5.1): cancel the run, relaunch the agent or not, pause a persona, and above all tell the
owner on Telegram. If the owner does not answer quickly, things wait. A workflow that blocks several times becomes **invalid**; personas can then only stack
tasks for it in the kanban until the coordinator and the owner repair it. The coordinator's
behaviour on incidents is defined by skills.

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

Temporary rights expire at a date or at the end of a given task, chosen when granted; never
silently extended.

### 7.3 Guard rule

An effect passes only if:

1. the caller holds the right on the tool or workflow;
2. the running workflow version declares that actuator;
3. none of these rights is revoked;
4. the fixed floor is respected;

all checked **at the moment of the effect**, against current state. Effects go through an outbox:
sent, failed or unknown.

```mermaid
flowchart TD
    effect["Effect requested"] --> r1{"Caller holds the right?"}
    r1 -- no --> deny["Refused"]
    r1 -- yes --> r2{"Running version<br/>declares the actuator?"}
    r2 -- no --> deny
    r2 -- yes --> r3{"Any right revoked?"}
    r3 -- yes --> deny
    r3 -- no --> r4{"Fixed floor respected?"}
    r4 -- no --> deny
    r4 -- yes --> outbox["Outbox intent"]
    outbox --> sent["Sent"]
    outbox --> failed["Failed"]
    outbox --> unknown["Unknown:<br/>never resent,<br/>owner told once"]
```

Tools must be **idempotent by end state**: if two workflows end with "delete the original mail",
the second delete reports success ("already deleted"), not an error.

### 7.4 Fixed floor

Whatever the rights, no workflow or persona can: use sudo or switch user; read or write outside
its folder; reach the assistant's database, configuration or secret store except through the
provided tools; open network from an N2 extension except to its declared domains; modify N3 code.

### 7.5 Secrets

- **No model ever sees a secret value.** Agents and workflows handle a name
  (`secret:github_token`); the engine injects the value when calling the tool or connector; logs
  and traces mask it.
- **Entry**: in the web app during the conversation with the coordinator; from Telegram, the
  coordinator sends a one-time link to a small web page. Never a value in a chat. Stored
  encrypted.
- **Scope**: one persona, one workflow or one connector; never global.
- **Lifetime**: a date, the end of a task, or permanent. The coordinator warns once before a
  provider-side expiry (e.g. an OAuth token).

## 8. N2 extensions

An extension is a manifest (declared inputs and tools, network domains, secret names, data schemas),
Python code and tests on fake data, written against the WithNav extension API. The coordinator
writes it on the owner's request.

- **Creation and update happen only in the web app**, on a page that shows the declarations, the
  diff from the previous version and the test results. Creating an extension includes setting up
  its authorizations (which workflows and personas may use it, which of its calls need the owner's
  approval at run time).
- **At run time**, when a workflow declares an authorization request before an N2 call, that
  request goes to Telegram like any other card (6.3).
- **Every command an extension runs is reviewed by the decision model**, as in WithNav's
  permission flow, against three rules: is it read-only, is it reversible, is it consistent with
  the goal of the run. A call that fails a rule is escalated to the owner as an authorization
  request instead of running.

It runs in an isolated process; every effect it requests passes the guard.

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
    wfcard -- no --> review{"Decision model:<br/>read-only? reversible?<br/>consistent with goal?"}
    review -- "passes" --> guard["Guard (Rust)"] --> run["Command runs<br/>in isolated process"]
    review -- "fails a rule" --> esc["Escalated to owner<br/>(authorization request)"]
```

## 9. Storage

SQLite, one database for the engine.

| Store | Holds |
| --- | --- |
| Events | admitted events (once per source and id); rejected suspects for review |
| Kanban | tasks (follow-up items), suggestions with expiry |
| Workflow outputs | outputs with dates: latest = current fact, history = journal |
| Scheduled events | clock and reminders |
| Private spaces | per persona or workflow: folder, key-value, memory |
| Definitions | workflows, personas, inputs, N2 extensions |
| Runs and history | runs, waits, traces |
| Rights and secrets | links, grants, expiries, revocations; encrypted secret vault |
| Outbox | effects: sent, failed, unknown |

Retention: event contents and run traces are kept 30 days; after that only the evidence reference
remains. Workflows marked sensitive at creation may set shorter retention or keep no contents.

**Mail is never copied into the assistant.** Mails stay in the mailbox, reachable through the mail
connector (MCP); an event keeps only the mail's reference and the extracted fields. Deleting mail
is expected to be a main activity, so a reference may stop resolving: workflows rely on extracted
fields and outputs, never on re-reading an old mail.

## 10. Surfaces

### 10.1 Telegram

Topics per persona, General for the coordinator, authorization requests with buttons. A digest
(starting point: a scheduled coordinator workflow, e.g. every morning) summarizes activity and open
suggestions. Quiet hours (e.g. 22:00–08:00): only authorization requests marked urgent go out.
This may later move to a dedicated persona.

### 10.2 Web app

1. Direct conversation with the coordinator.
2. Kanban.
3. Workflows: graph, rights, simulations, run history (path, decisions, outputs, effects, waits).
4. Personas: tools, rights, memory.
5. Inputs and their health.
6. Secret entry pages and N2 extension creation pages (declarations, diff, tests, authorizations).
7. Mails rejected by the injection filter, for review.
8. Settings for the deployer (models, providers, API keys, appearance...).

Later (after the first version): a workflow may ship its **own web UI** (JS or Wasm), so the
interface grows without designing everything upfront.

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
   to me, so that we share one to-do board.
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
    role, API keys, decision model, quiet hours, appearance, Telegram bot and topics, data
    retention), so that I can run the assistant without editing files or restarting it by hand.

## 12. To specify before implementing

Raised by the 2026-12-02 reviews; technical contracts, not owner decisions:

- **Run persistence**: what a run saves (current node, variables, loop index, completed model and
  tool results, child run), commit order against the outbox intent, and how an agent node resumes
  after a restart without redoing tool calls already made.
- **Kanban task states**: statuses, who may make each transition, delivery lease and
  acknowledgement (a crash must not wake a persona twice), result schema, and a causal chain id
  plus remaining budget carried across events, tasks and workflow calls so loops through several
  personas are caught.
- **Authorization request binding**: bound to the exact change (hash of the definition and its
  actuator list), consumed once, invalidated when its run is cancelled or its preconditions change.
- **Guard callers**: how the rule applies to an event-started workflow (no persona), a nested call
  and a persona's direct tool use.
- **Duplicate sends**: end-state idempotency covers deletions, not sends; two workflows sending the
  same message are two intents. Define a shared business key where duplicates must be suppressed.
- **Output schemas**: how a schema evolves without breaking callers and output history; which run
  is "latest" when runs finish out of order.
- **Monty limits**: time, memory, output size, clock and randomness, failure behaviour.
- **N2 isolation**: the mechanism (process, filesystem, network allow-list) verified on the target
  host; N2 stays disabled until it is. Reuse the existing MCP stdio client and tool scopes as the
  transport.
- **Secret vault key**: where the key lives (outside the database), behaviour when it is missing at
  boot, rotation, backup.
- **Clock catch-up** after downtime and the time zone rule.
- Existing code to reuse: owner grants and exact-set version grants (`workflow/mandate.rs`), edit
  replay (`workflow/edit/replay.rs`), pairing for one-time links, persona hosts and the bus's
  next-turn delivery.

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
| Decision | authorization request (or a question) |
| Reminder | scheduled event |
| Watch | a workflow on the clock input plus its configuration |
| Current fact | latest dated workflow output |
| Journal entry | workflow output history |
| Persona mandate | rights on workflows, tools and inputs |
| Coordinator (did both talking and dispatching) | Coordinator (conversation) + Dispatcher (internal) |
