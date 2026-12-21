# Technical specification 1: execution core

Status: **Proposed**, 2026-12-03, revised after the Astra and Fable reviews. Product specification:
[assistant-engine.md](../assistant-engine.md) (sections 2.3, 4, 6.5). Settled with the owner in the
technical grill of 2026-12-03.

Scope: what happens between "an event is admitted" and "an effect has left the assistant": how a
run is created, claimed, advanced, saved, retried, cancelled and resumed after a restart. Storage
layout is [zoom 2](02-data-and-storage.md); the kanban and dispatcher are zoom 4.

## 1. Vocabulary

| Term | Meaning |
| --- | --- |
| **Run** | One execution of one workflow definition, started by one event or one call. |
| **Node result** | The JSON value a node produced, validated against the node's declared output schema. |
| **Checkpoint** | The saved state of a run after a node finished: which nodes are done, their results, the next node. |
| **Effect** | Anything that leaves the assistant: a mail sent, a Telegram message, an outside API call that changes something. |
| **Effect key** | Identifies one effect attempt: run + node + loop iteration + attempt number. The second invoice of a loop is a different effect, not a retry of the first. |
| **Effect record** | The row tracking one effect key: `intent` → `dispatching` → `sent`, `failed`, `refused` or `unknown`. |
| **Worker** | A task of the engine that claims a queued run and advances it node by node. |
| **Claim** | A worker's ownership of a run, with an expiry it renews while working. |

## 2. Advancing a run: one checkpoint per node

The engine does not replay workflows. It runs a node, saves its result, then moves to the next
node. After a restart, it resumes from the last saved checkpoint.

Reasons: workflows are short data graphs (a few minutes at most, product spec 2.3), and every node
result must be saved anyway for the run history. Deterministic replay (re-running the whole
workflow and reading recorded results back) would require strictly deterministic definitions and
make every definition change delicate, for no gain at this size.

A node counts as **finished only when its result is committed**. A model that replied but whose
reply was not yet saved is not finished: on resume it is called again.

## 3. Admission: where a run is born

One database transaction does four things:

1. rechecks source authorization and applicable freshness, serialized with revocation;
2. resolves existing keys by canonical digest before current kind and schema checks. A match
   returns the original admission ID; a mismatch records a conflict. Only valid new keys are inserted;
3. finds the workflows subscribed to the event's kind;
4. creates one run in state `queued` per subscribed workflow, with an **admission sequence number**
   that fixes its order. A workflow that is disabled (being edited) or invalid still gets its run,
   in state `held`: it starts after the workflow is re-enabled, on the new version. Runs held by a
   deleted workflow are dropped.

Admission returns a per-event outcome inside its caller’s transaction: admitted, duplicate,
conflict or invalid. Mail dispositions, events/runs, cursor, reconciliation and successful health
checkpoint commit together per account batch. Known keys are not refetched; coverage is best
effort. Extension polls commit staged key-value writes and cursor with the batch (zoom 7).

The promise is **one run record per (event, workflow)**, not exactly-once execution of outside
effects; section 6 handles effects.

```mermaid
sequenceDiagram
    participant S as Source
    participant A as Admission (one transaction)
    participant Q as Run queue
    participant W as Worker

    S->>A: parsed event or poll batch
    A->>A: recheck authorization and look up digest
    opt valid new key
        A->>Q: insert event and one run per subscribed workflow
    end
    opt poll batch
        A->>A: commit outcomes with checkpoint
    end
    A-->>S: outcome after commit
    W->>Q: claim the oldest eligible run
    W->>W: run nodes, checkpoint after each
```

## 4. Workers, claims and order

- A fixed **worker pool**, 4 workers by default, configurable in settings.
- A worker **claims** the oldest eligible run (lowest admission sequence) in one transaction, with
  an expiry it renews while working. A worker whose claim expired cannot write any more: its
  writes are refused, and the run is reclaimed. Reclaiming is safe because of section 6: an effect
  that was dispatching becomes doubtful, never blindly resent.
- Each workflow declares a **mode**:
  - `parallel` (default), with a maximum number of simultaneous runs of this workflow;
  - `queued`: one run at a time, in admission order. A failed or cancelled run frees the turn.
- **Waiting never holds a worker.** A run waiting for a card or for a child workflow releases its
  worker and is resumed by any worker when the answer or the child result arrives. A `queued` run
  waiting for a card **keeps its turn** in its workflow's queue (accepted by the owner: several
  pending cards could hold the queue for hours, which is unlikely in practice).
- A child run started by a parent's "call workflow" node is claimed like any run; because the
  parent released its worker, four parents waiting on four children cannot starve the pool.
- **Self-deadlock**: a `queued` workflow that would call itself, directly or through other
  workflows, is refused when the definition is validated (zoom 3), not at run time.

## 5. Data between nodes

Every node produces a **JSON value validated by the JSON Schema** it declares. A run keeps a map
"node id → result" (with one entry per iteration inside a loop); later nodes refer to earlier
results by path (e.g. `extract.amount` in a condition). One format everywhere: easy to save, to
show in the history, to validate, and readable by expressions, sandboxed code and models alike.
How the JSON is stored is decided in zoom 2; wire formats of the APIs in zoom 7.

## 6. Effects

### 6.1 Two commits around every effect

```mermaid
sequenceDiagram
    participant W as Worker
    participant DB as Database
    participant X as Outside (mail, Telegram, API)

    W->>DB: commit 1 transaction: check live rights and claim or lock fence, record decision
    alt refused
        DB-->>W: refused record, result and checkpoint committed; no call
    else allowed
        DB-->>W: dispatching record committed (effect key, Message-ID, account)
        W->>X: call (outside any transaction)
        X-->>W: answer, error or timeout
        W->>DB: commit 2: outcome + node result + next checkpoint, together
    end
```

- **Commit 1** happens immediately before the call. The [guard](06-rights-guard-secrets.md#2-the-guard)
  checks live rights, expiry and the claim or lock fence in the same writer transaction that
  records `dispatching`; no successful guard check can be carried into a later transaction.
  Revocation committed first refuses dispatch; revocation committed later does not undo it.
  Commit 1 stores the
  effect key and everything needed to check the outside world later (for mail: the `Message-ID` the
  engine generated and the sending account).
- **Commit 2** stores the outcome, the node result and the next checkpoint **in one transaction**,
  so a crash can never leave "sent" without the node result.
- A **guard refusal** is its own outcome (`refused`), never a doubt.
- A **timeout is a doubt, not a failure**: the remote side may have acted. Only a definite error
  (connection refused before sending, explicit rejection) is `failed` and may be retried, with the
  same effect key and the same `Message-ID`.

### 6.2 Doubt at restart

A record still `dispatching` at restart (or after a timeout) is in doubt. **Never blindly resend
a possibly applied mutation** (product spec 6.5). Repeating an operation declared idempotent is
safe because it cannot apply the effect a second time; every retry still passes the live guard.
Each actuator declares an **effect class**:

| Class | Examples | On doubt |
| --- | --- | --- |
| read | read a mail, call a read-only API | call again |
| idempotent | delete a mail, mark as read | call again; "already done" counts as success |
| verifiable | send a mail, *if* the connector can search Sent by `Message-ID` for that account | check: **confirmed sent** → `sent`; **confirmed not sent** → `failed`, may be retried; **cannot establish** → `unknown` |
| non-idempotent | Telegram message, outside API without a check | `unknown` |

- Only an unresolved outcome (`unknown`) creates an **effect-recovery incident**. That transition
  atomically stops the run and creates **one** incident task for the coordinator, who
  tells the owner with the context; the owner says whether the message arrived and decides.
  Telegram messages included: no resend, even to the owner.
- "Cannot establish" covers: the server accepted a mail that the client never copied to Sent, a
  provider that rewrites `Message-ID`, Sent copies disabled or deleted, a mail still in the outbox,
  a Sent folder that cannot be read. Today's mail connector can neither send nor search by header,
  so **mail sending is non-idempotent until the connector proves it can verify**.
- **Cards**: the guarantee is **one accepted answer, applied once**, not one physical message. A
  crash after Telegram accepted an unanswered card is a doubt like any Telegram message. If the
  outcome remains unresolved, the coordinator tells the owner. The card's single request id (bound to the exact change) makes a
  second answer impossible to apply. The current Telegram outbox already records queued / sending /
  sent / ambiguous / failed with unique keys and card tokens, and is reused as the Telegram effect
  record.

```mermaid
flowchart TD
    start["Effect in doubt<br/>(dispatching at restart, or timeout)"] --> cls{"Effect class"}
    cls -- read --> again["Call again"]
    cls -- idempotent --> again2["Safe retry after live guard check<br/>'already done' = success"]
    cls -- verifiable --> check{"Look for Message-ID<br/>in Sent"}
    check -- "confirmed sent" --> sent["sent"]
    check -- "confirmed not sent" --> retry["failed: retry allowed"]
    check -- "cannot establish" --> unknown
    cls -- non-idempotent --> unknown["unknown: run stops,<br/>one incident, owner decides"]
```

### 6.3 Node-level restart rules

From product spec 4.5: a node interrupted before commit 1 is run again; a model or decision node
whose result was committed is not called again; an interrupted agent restarts in a new session only
if it had produced no effect yet, otherwise its task becomes `blocked: interrupted`.

### 6.4 The `agent` step

An `agent` step runs the workflow's own persona for a bounded job, never a full persona session
(no conversation, no history, no memory facts). The definition fixes everything the owner approves:

- `goal` and the N0 `arguments` projected as its only data;
- `tools`: the exact allowlist, empty for none. An entry is a native tool (`read`, `grep`, `glob`,
  `fetch`, `write`, `edit`, `bash`) or `workflow:<id>` of a callable workflow whose callable
  contract allows the workflow's persona. The approved version is the grant: a tool is usable
  only when the step lists it, and a workflow tool still needs the persona's execute right at
  each call. The approval card names every tool and marks `bash`, `write`, `edit`, `fetch` and
  workflow tools as able to act outside;
- `max_turns` from 1 to 20, enforced by the host loop, plus `max_output_tokens` and `timeout_s`;
- an optional `result`: a closed object schema, checked at definition time like a callable input.
  Later steps read `<step>.answer` (text) when there is none, and `<step>.result.<field>`, typed,
  when there is one (the final answer must then parse into it, and `answer` is not offered).

A workflow tool that leads back to the workflow itself is refused when the definition is
validated, like a `call` step. A step with `tools: []` and `max_turns: 1` is the original
one-turn text step and keeps its meaning.

## 7. Calls between personas and workflows

- **A persona calls a workflow synchronously or in the background; the agent chooses.**
  - Synchronous: the tool call stays open until the run ends. It inherits the workflow's limits
    (section 8). It blocks only the session of that task, never the whole persona. The harness's
    default tool-call timeout must not apply to this tool.
  - Background: the call returns a run id at once. **A background run is always attached to a
    kanban task**: the task that made the call, or a new task created for it if there is none
    (e.g. a call from the owner's conversation). The result arrives as an update of that task, and
    the dispatcher wakes the persona with it.
- **Every call carries a request id**, stored with the run it starts. If the persona's session dies
  during a synchronous call, the run continues to its end and its result is attached to the
  persona's task, as for a background call. If the persona asks again with the same request id, it
  gets the existing run's result instead of starting a second run (no duplicate reminder).
- **Callable workflows reach a persona as host tools, by a pin or by a search; the grant decides,
  never the pin.** A persona's conversation is offered, when it holds at least one execute grant
  on an enabled callable workflow:
  - one tool per *pinned* workflow (the active version lists the persona in `callable.pin` **and**
    the persona holds an unrevoked execute grant), with `callable.description` as its description and
    `callable.input` as its parameters;
  - `workflow_search {query?}`: the workflows the persona may call and has no tool for, each with its
    id, a description cut at 100 characters and its input schema, filtered case-insensitively on id and
    description, at most 20 per answer;
  - `workflow_call {workflow, arguments}`.

  A persona with no authorized callable workflow is offered none of the three, and a search never
  lists a workflow the persona may not call. The same workflow can be pinned for one persona and
  only searchable for another. The Coordinator chooses `allow` and `pin` per persona when it proposes
  the workflow; the owner approves both on the card.
- **A tool call is one call request.** Its request id is the session id and the model's tool-call
  id, so a turn replayed after a restart reaches the same run instead of starting a second one. The
  tool admits the call, then waits for its terminal state for at most the workflow's
  `limits.allowance_s` (and never more than 30 minutes), on the engine clock, and answers
  `{state, outputs, failure_cause?}`; a run still going then answers `{state: "running", run_id}` and
  continues. A call refused for lack of a grant, and a call for an unknown workflow, get the same
  tool error, so a persona never learns what another may call.
- **Call runs are driven by the host's event-run loop** (`run_event_runs`), which an admitted call
  wakes at once. That loop drives the `workflow_call` source alone for them; the drains that follow a
  note or a demonstration invoice still drive their own sources only.
- The tool set of a session is fixed when it starts: a workflow approved or pinned later reaches the
  persona's next conversation, and a revoked grant is refused at the call.
- **A workflow calling a workflow is always synchronous** and releases its worker while it waits.
  A `call` step uses the parent's persona and the stable request ID `<run id>:<step id>`.
  Admission and parking are atomic; the worker requeues the parent after the child is terminal.
  Waiting does not consume the parent's allowance. Success exposes `<step>.outputs.<name>`;
  a changed output contract, refusal, or unsuccessful completion fails the step.
  Cycles and a sixth call are refused.
  After 24 hours the wait expires; expiry or cancellation of the parent requests cancellation of the child.

```mermaid
flowchart LR
    p["Persona (task session)"] -- "sync call (request id)" --> r1["Run"] -- "result = tool result" --> p
    r1 -. "session died: result" .-> t
    p -- "background call (request id)" --> r2["Run"]
    r2 -- "attached to" --> t[("Kanban task<br/>(existing or created)")]
    t --> d["Dispatcher"] --> p2["Persona session<br/>(woken with the result)"]
    wf["Workflow node"] -- "always sync, depth ≤ 5,<br/>worker released" --> child["Child run"] -- "output of the node" --> wf
```

## 8. Limits, failures, cancellation

**Time limits.** Each run has an **execution allowance** (about 3 minutes, configurable per
workflow) that counts its own worker time only: node execution and retries. Time waiting in the
queue, waiting for a card and host downtime do not count. The remaining allowance is saved with
each checkpoint, so a restart does not reset it. Each node also has a timeout. When a node or the
allowance runs out, the run stops starting new effects, any effect in flight is treated as a doubt
(6.2), and the run ends in `timed out`.

**Cards** expire one hour after creation, except non-urgent cards created during quiet hours
expire one hour after quiet hours end (zoom 10). Expiry means refusal. An N2 card releases the
worker, freezes the invocation and pauses execution allowance. On resume the run is reclaimed
and its new claim generation checked at dispatch. N2 commit 1 occurs at the mutating request.

**Retries and failure branch.** Each node declares a retry count with a delay (defaults: 2 for
reads, 0 for non-idempotent effects) and an optional failure branch. Without a failure branch the
run ends in `failed`. A model that returns JSON not matching the node's schema gets **one** retry
with the validation error, then counts as a failure.

**Invalid workflow.** Counted per workflow, in the order runs finish:

- `failed` and `timed out` runs increment the counter; **three in a row make the workflow
  invalid**, in the same transaction as the third outcome and its single incident task;
- a run that ends in success, or that took its failure branch, resets it;
- `cancelled` runs neither increment nor reset it;
- guard refusals caused by revocation neither increment nor reset it, even when the refusal ends
  the run or takes its failure branch;
- failures caused by an unreachable outside service (a source marked "couldn't check", a connector
  down) do not count: the source's health reports them;
- node retries do not count separately.

**Cancellation** (by the owner, or by the coordinator's incident tools) happens between nodes; the
current node finishes first. A model call **without tools** can be interrupted at once. A model
call **with tools**, or an actuator, is not cut in the middle of an effect: it finishes or times
out (and its effect becomes a doubt). A pending card is withdrawn.

```mermaid
stateDiagram-v2
    [*] --> Queued: admitted or called
    [*] --> Held: workflow disabled or invalid
    Held --> Queued: workflow re-enabled
    Queued --> Running: worker claims it
    Running --> Running: node done, checkpoint
    Running --> Waiting: card or child run (worker released)
    Waiting --> Queued: answer, expiry or child result
    Running --> Succeeded: last node done
    Running --> Failed: node failed, no failure branch
    Running --> TimedOut: allowance or node timeout
    Running --> Stopped: effect outcome unknown
    Running --> Cancelled: cancel between nodes
    Waiting --> Cancelled: card withdrawn
    Succeeded --> [*]
    Failed --> [*]
    TimedOut --> [*]
    Stopped --> [*]
    Cancelled --> [*]
```

## 9. Run history and measurements

For each node the engine keeps: its input and output (secrets masked, contents dropped or shortened
for workflows marked sensitive), its duration, and for model nodes the model, tokens and cost, for
decision nodes the decision taken. Kept 30 days. This feeds the run history screen and the
personas' daily budget.

The engine is **instrumented** from the start: durations of admission, claims, nodes, effects and
database transactions, queue lengths and waiting times, exported as tracing spans and counters, so
performance is measured before anyone changes the storage or scales up.

## 10. Checks (contracts this zoom must prove)

| Contract | Proof |
| --- | --- |
| An event is admitted once per (source, id); different content under the same id is a conflict | duplicate delivery, same and different content |
| Each subscribed workflow gets one run per event, including while disabled (held) | admission with a disabled workflow, re-enable, run uses the new version |
| Mail checkpoint and dispositions advance together | crash before / after the account batch commit |
| Two workers never advance the same run; a superseded worker cannot write | two workers racing; claim expiry with a paused worker |
| `queued` mode keeps admission order, including across a card wait and a failed run | three runs, the first waits for a card, the second fails |
| Nested calls never starve the pool | four parents each calling a child with four workers |
| A queued workflow calling itself is refused at validation | A → B → A definition |
| A run resumes at every node boundary without redoing a committed node | crash injection after each commit |
| A loop resumes at the right iteration | crash after the 2nd of 3 sends |
| A committed model result is never requested again; an uncommitted one is | fake model counting calls, crash before / after commit |
| A crash between outcome and checkpoint cannot happen (one commit) | crash injection around commit 2 |
| A revoked refusal is neither a doubt nor a streak outcome | revoke on both sides of commit 1; finish refused runs with and without a failure branch |
| A timeout followed by a retry sends at most once | fake mail server that accepts then times out |
| No effect in doubt is blindly resent; only unresolved outcomes produce an effect incident | crash between commit 1 and commit 2, per effect class |
| A verifiable mail is resent only on "confirmed not sent" | fake connector: found, not found, Sent unreadable, rewritten Message-ID |
| A card is answered and applied at most once | double answer on Telegram and web, answer after cancel, answer after expiry across a restart |
| A synchronous call survives the caller's session dying, and a repeated request returns the same run | kill the session mid-call, call again with the same request id |
| The execution allowance survives a restart and covers children and retries | child exhausting its parent's allowance; restart mid-run |
| Cancellation never cuts an effect; a model call without tools is cut at once | cancel during a slow fake actuator and during a long model call |
| Three failed or timed-out runs make the workflow invalid; cancellations and outside outages do not count | interleaved runs with cancellations and connector-down failures |

## Active time and child calls (proposed, pending owner review)

This amendment is a proposed implementation of sections 7–8, not an owner-approved change.

- **Charge worker time only.** Each claimed run measures elapsed monotonic time from worker acquisition through node execution and retry handling; queue time, host downtime and card waits are excluded. Reason: inactive waiting must not consume execution allowance.
- **Persist at every checkpoint.** The worker samples its monotonic clock, subtracts elapsed active time from the saved remaining allowance with saturation at zero, and writes the result with the node result and next position in the fenced checkpoint transaction. Reason: a restart must not reset the budget or separate a result from its charge.
- **Pause a waiting parent.** Before releasing its worker for a child, the parent charges its elapsed active interval and saves the remaining allowance. It is not charged while released; cap the child's available allowance to the lesser of its own limit and the parent's saved remaining allowance. At child completion debit the parent's allowance by the child's accumulated active work, including descendants. Reason: child execution counts without charging queue or wait time twice or exceeding the parent's budget.
- **Atomically create and park.** One fenced writer transaction saves the parent position and allowance, marks it waiting on a uniquely identified child call, clears the parent claim, and creates the child run with depth incremented. Reason: a crash cannot leave a child without its waiting parent or strand a parent without a child.
- **Atomically deliver the child result.** One writer transaction records child completion and output, debits the parent's remaining allowance for the child's active work, writes the calling node's result and next position, and makes the parent queued and claimable. Reason: a restart must not apply a child result or charge it twice.
- **Respect exhaustion.** A parent with no remaining allowance cannot start another node or effect; an effect already in flight is handled as a doubt. Reason: child work must not bypass the parent's execution limit.
- **Bound interrupted work.** At claim, atomically reserve a bounded active-time slice from remaining allowance; each checkpoint reconciles measured monotonic elapsed time and unused reservation. After a crash, charge the entire outstanding reservation rather than reconstructing a monotonic instant. Reason: repeated crashes cannot obtain free active time, and downtime is not measured as active time.
- **Retain restart evidence.** The child persists its charged active duration, remaining allowance and outstanding reservation; the parent debit uses that persisted total exactly once. Reason: process-local monotonic instants cannot be restored after a restart.
Schedule steps park the same run with the claim released and allowance preserved. The writer commits the deadline and waiting state together; the deadline is keyed by run, step, and loop iteration. A due sweep requeues eligible runs through a guarded state transition, including overdue waits after a restart. Paused workflows and personas defer the wake; cancellation uses the run's ordinary terminal path.
