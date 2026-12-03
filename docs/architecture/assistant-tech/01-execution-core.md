# Technical specification 1: execution core

Status: **Proposed**, 2026-12-03. Product specification: [assistant-engine.md](../assistant-engine.md)
(sections 2.3, 4, 6.5). Settled with the owner in the technical grill of 2026-12-03.

Scope: what happens between "an event is admitted" and "an effect has left the assistant": how a
run is created, advanced, saved, retried, cancelled and resumed after a restart. Storage layout is
the subject of [zoom 2](README.md); the kanban and dispatcher of zoom 4.

## 1. Vocabulary

| Term | Meaning |
| --- | --- |
| **Run** | One execution of one workflow definition, started by one event or one call. |
| **Node result** | The JSON value a node produced, validated against the node's declared output schema. |
| **Checkpoint** | The saved state of a run after a node finished: which nodes are done, their results, the next node. |
| **Effect** | Anything that leaves the assistant (a mail sent, a Telegram message, an outside API call that changes something). |
| **Effect record** | The row written *before* an effect starts and updated *after* it ends: `started`, then `sent`, `failed` or `unknown`. |
| **Worker** | A task of the engine that takes a queued run and advances it node by node. |

## 2. Advancing a run: one checkpoint per node

The engine does not replay workflows. It runs a node, saves its result, then moves to the next
node. After a restart, it resumes from the last saved checkpoint.

Reasons: workflows are short data graphs (a few minutes at most, product spec 2.3), and every node
result must be saved anyway for the run history. Deterministic replay (re-running the whole
workflow and reading recorded results back) would require strictly deterministic definitions and
make every definition change delicate, for no gain at this size.

## 3. Admission: where a run is born

One database transaction does three things:

1. stores the event, unique per (source, event id); a duplicate is acknowledged and dropped;
2. finds the workflows subscribed to the event's kind;
3. creates one run in state `queued` per subscribed, enabled workflow.

If the host crashes right after the commit, nothing is lost: the event and its queued runs exist,
and a worker picks them up. If it crashes before, the source delivers the event again and
deduplication keeps it unique. Each workflow therefore handles each event exactly once.

```mermaid
sequenceDiagram
    participant S as Source
    participant A as Admission (one transaction)
    participant Q as Run queue
    participant W as Worker

    S->>A: event (source, id, kind, payload)
    A->>A: store event if new (unique source + id)
    A->>A: find subscribed workflows
    A->>Q: one queued run per workflow
    A-->>S: acknowledged (after commit)
    W->>Q: take a queued run
    W->>W: run nodes, checkpoint after each
```

## 4. Concurrency

- A fixed **worker pool**, 4 workers by default, configurable in settings.
- Each workflow declares a **mode**:
  - `parallel` (default), with a maximum number of simultaneous runs of this workflow;
  - `queued`: one run at a time, in arrival order (useful when order matters, e.g. invoices).

## 5. Data between nodes

Every node produces a **JSON value validated by the JSON Schema** it declares. A run keeps a map
"node id → result"; later nodes refer to earlier results by path (e.g. `extract.amount` in a
condition). One format everywhere: easy to save, to show in the history, to validate, and readable
by expressions, sandboxed code and models alike. How the JSON is encoded on disk is decided in
zoom 2; wire formats of the APIs in zoom 7.

## 6. Effects and restart

Before an effect starts, the engine writes an effect record `started` in the same transaction as
the checkpoint that leads to it; after the effect ends it writes `sent` or `failed`. A record still
`started` at restart is in doubt. Each actuator declares an **effect class** that says what to do:

| Class | Examples | On doubt at restart |
| --- | --- | --- |
| read | read a mail, call a read-only API | call again |
| idempotent | delete a mail, mark as read | call again; "already done" counts as success |
| verifiable | send a mail | run the actuator's check, then decide |
| non-idempotent | an outside API call with no check | mark `unknown`; never resent; coordinator tells the owner once |

- **Mail is verifiable.** The engine sets its own unique `Message-ID` header before sending. At
  restart the check looks for that `Message-ID` in the Sent folder through the mail connector. Found:
  `sent`. Not found after a grace delay (the client may send before it copies to Sent): safe to
  send again.
- **Telegram messages to the owner are resent on doubt.** The Bot API cannot read back what a bot
  sent, so they cannot be verified; a duplicate notice in the owner's own topic is a nuisance, a
  lost one is worse.
- **Cards are the exception**: before resending a card, the engine checks its own database for an
  answer, so the owner never answers the same card twice.

```mermaid
flowchart TD
    start["Restart: effect record still 'started'"] --> cls{"Effect class"}
    cls -- read --> again["Call again"]
    cls -- idempotent --> again2["Call again<br/>'already done' = success"]
    cls -- verifiable --> check{"Actuator check<br/>(e.g. Message-ID in Sent)"}
    check -- found --> sent["sent"]
    check -- "not found after grace delay" --> resend["Send again"]
    cls -- non-idempotent --> unknown["unknown: never resent,<br/>coordinator tells the owner once"]
```

Node-level restart rules (product spec 4.5): a node interrupted before any effect started is run
again; a finished model or decision node is not called again, its saved result is reused; an
interrupted agent restarts in a new session only if it had produced no effect yet, otherwise its
task becomes `blocked: interrupted`.

## 7. Calls between personas and workflows

- **A persona calls a workflow synchronously or in the background; the agent chooses.**
  - Synchronous: the tool call stays open until the run ends. It inherits the workflow's limits
    (about 3 minutes of computation, plus at most one hour waiting for a card). It blocks only the
    session of that task, never the whole persona.
  - Background: the call returns a run id at once. **A background run is always attached to a
    kanban task**: the task that made the call, or a new task created for it if there is none
    (e.g. a call from the owner's conversation). The result arrives as an update of that task, and
    the dispatcher wakes the persona with it.
- **A workflow calling a workflow is always synchronous.** The child's result is the output of the
  calling node; the child's time counts in the parent's limit. Anything long goes through a kanban
  task. Call depth is limited to 5, which stops circular calls (A calls B calls A).

```mermaid
flowchart LR
    p["Persona (task session)"] -- "sync call" --> r1["Run"] -- "result = tool result" --> p
    p -- "background call" --> r2["Run"]
    r2 -- "attached to" --> t[("Kanban task<br/>(existing or created)")]
    r2 -- "result" --> t --> d["Dispatcher"] --> p2["Persona session<br/>(woken with the result)"]
    wf["Workflow node"] -- "always sync, depth ≤ 5" --> child["Child run"] -- "output of the node" --> wf
```

## 8. Failures, retries, cancellation

- Each node declares a **retry count** with a delay (defaults: 2 for reads, 0 for non-idempotent
  effects) and an optional **failure branch**.
- Without a failure branch, the run stops in `failed`, visible in the history. **Three consecutive
  failed runs** make the workflow **invalid** (watchdog, product spec 6.4).
- A model that returns JSON not matching the node's schema gets **one** retry with the validation
  error, then counts as a failure.
- **Cancellation** (by the owner, or by the coordinator's incident tools) happens **between nodes**,
  never in the middle of an effect: the current node finishes, then the run stops in `cancelled`.
  A running LLM call, which has no outside effect, can be interrupted at once. A pending card is
  withdrawn.

```mermaid
stateDiagram-v2
    [*] --> Queued: admitted or called
    Queued --> Running: worker takes it
    Running --> Running: node done, checkpoint
    Running --> WaitingCard: ask authorization node
    WaitingCard --> Running: answered or expired (1 h)
    Running --> Succeeded: last node done
    Running --> Failed: node failed, no failure branch
    Running --> Cancelled: cancel between nodes
    WaitingCard --> Cancelled: card withdrawn
    Succeeded --> [*]
    Failed --> [*]
    Cancelled --> [*]
```

## 9. Run history

For each node the engine keeps: its input and output (secrets masked, contents dropped or shortened
for workflows marked sensitive), its duration, and for model nodes the model, tokens and cost, for
decision nodes the decision taken. Kept 30 days. This feeds the run history screen and the personas'
daily budget.

## 10. Checks (contracts this zoom must prove)

| Contract | Proof |
| --- | --- |
| An event is admitted once per (source, id) and each subscribed workflow runs once for it | admission test with duplicate delivery and crash before / after commit |
| A run resumes after a crash at every node boundary without redoing a finished node | crash-injection test at each checkpoint |
| A finished model node is never called again on resume | fake model counting calls |
| A non-idempotent effect in doubt is never resent and is reported once | crash between "started" and outcome; fake actuator counting sends |
| A verifiable mail in doubt is resent only when absent from Sent after the grace delay | fake mail connector with and without the Message-ID |
| A card is never sent twice for one request | crash after send; check answered state |
| Call depth above 5 is refused | A → B → A definition |
| Cancellation never interrupts an effect | cancel during a slow fake actuator |
| Three consecutive failed runs make the workflow invalid | failing fake node |
