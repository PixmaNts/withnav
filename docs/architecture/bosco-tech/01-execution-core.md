# Technical specification 1: execution core

Status: **in service in part**. Planned: retries, a branch taken on failure, and calls in the background.
Product specification: [bosco-engine.md](../bosco-engine.md) (sections 2.3, 4, 6.5).

What happens between "an event is admitted" and "a call has left Bosco": how a run is created,
claimed, advanced, saved, cancelled and resumed after a restart.

## 1. Vocabulary

| Term | Meaning |
| --- | --- |
| **Run** | One execution of one workflow definition, started by one event or one call. |
| **Step result** | The JSON value a step produced, checked against its declared shape. |
| **Checkpoint** | The saved state of a run after a step finished: its result and the next position. |
| **Effect** | One tool call of a `tool` step, recorded before it leaves. |
| **Worker** | A task of the engine that claims a queued run and advances it step by step. |
| **Claim** | A worker's ownership of a run, with an expiry. |

## 2. Advancing a run: one checkpoint per step

The engine does not replay workflows. It runs a step, saves its result, then moves to the next one. After
a restart, it resumes from the last checkpoint.

Reason: workflows are short, and every step result must be saved anyway for the run history. Replaying a
whole workflow from recorded results would require strictly deterministic definitions and make every
definition change delicate, for no gain at this size.

A step is **finished only when its result is committed**. A model that replied but whose reply was not
saved yet is asked again.

## 3. Admission: where a run is born

One database transaction:

1. checks that the workflow, or the HTTP source, is in service;
2. looks up the event's identity, (source, id): an event already stored starts nothing again. A note
   with the same reference and another content is refused as a conflict;
3. stores a new event with an **admission sequence number**, which fixes the order;
4. creates one run, pinned to the active version, of the workflow the trigger names. An HTTP source's
   event names none: every workflow subscribed to it gets one, as below.

| The workflow | What its run becomes |
| --- | --- |
| enabled | `queued` |
| paused | `queued`, and no worker takes it before the resume |
| invalid, or its persona is paused | `held` |
| retired | no run; the event is not kept for it |

The comparison covers the payload alone, in canonical JSON, so a note sent again later is the same note.
For an HTTP source, the first content seen for an id wins. A trigger learns the outcome only after the
commit.

The promise is **one run per (event, workflow)**. It is not "a tool is called exactly once": section 6
covers calls.

## 4. Workers, claims and order

- One loop drives the runs of every trigger, each source in its own task and several runs at once, so
  a slow run holds back neither another source nor another workflow. A note, a source's reading and a
  start of Bosco also drive their own runs.
- A worker **claims** the oldest eligible run for 60 seconds, and can renew the claim while a step runs. A
  worker whose claim expired cannot write any more; the run is queued again.
- Two runs of one workflow never execute at the same time. Each workflow declares a **mode**:
  - `parallel` (default): a run waiting for a question or a call does not hold back the next one;
  - `queued`: one run at a time, in admission order. A run waiting for a question keeps its turn. A failed or
    cancelled run frees it.
- **Waiting never holds a worker.** A run waiting for a question, a date or a called workflow releases its
  worker and is queued again when the wait ends.

## 5. Data between steps

Every step produces a JSON value. Later steps read earlier results by path (`extract.amount`). One format
serves everywhere: easy to save, to show in the history, to check, and readable by expressions, N1
programs and models alike.

## 6. Effects

### 6.1 Two commits around every call

```mermaid
sequenceDiagram
    participant W as Worker
    participant DB as Database
    participant X as Tool

    W->>DB: commit 1: check the rights and the claim, record the call as dispatching
    alt refused
        DB-->>W: refused, no call
    else allowed
        DB-->>W: single-use permit
        W->>X: call (outside any transaction)
        X-->>W: answer, error or timeout
        W->>DB: commit 2: outcome, step result and next position, together
    end
```

- **Commit 1** happens immediately before the call. A right withdrawn before it refuses the call; one
  withdrawn after it does not undo the call.
- **Commit 2** is one transaction, so a crash can never leave "sent" without the step's result.
- A **timeout is a doubt, not a failure**: the tool may have acted, unless it only reads.

### 6.2 Doubt at restart

A call still `dispatching` at restart, or without an answer, is in doubt. **A call that may have acted is
never sent again.**

| Class | Which calls | On doubt |
| --- | --- | --- |
| `read` | native reading tools (`read`, `grep`, `glob`, `fetch`), an MCP tool its server declares as only reading (`readOnlyHint`) | called again, three times at most in all; then the step fails, without an incident |
| `non_idempotent` | every other MCP call | outcome `unknown`: the run stops, one incident is recorded, the owner decides |

A third class, `idempotent`, is an app's write kept once under the call's name: it is called again
after a restart. `EffectClass::may_leave_again` (`bosco-core`, `execution.rs`) is the one place that
decides; the tool says whether it only reads, and the class is noted as the call leaves. It is asked
again each time: a call noted as a read never reaches a tool that no longer says so.

Bosco's own Telegram messages are not effects of a run: the channel marks each just before it
leaves, and sends it again only when nothing left.

### 6.3 Restart rules by step

- A step interrupted before commit 1 runs again.
- A model or decision step whose result was committed is not asked again.
- An interrupted `agent` step starts again only if none of its tool calls may have acted. Otherwise the
  run ends with an unknown outcome. Cut three times during a read, it fails without an incident.

### 6.4 The `agent` step

An `agent` step runs the workflow's own persona for a bounded job, never a full persona session
(no conversation, no history, no memory facts). The definition fixes everything the owner approves:

- `goal` and the N0 `arguments` projected as its only data;
- `tools`: the exact list, empty for none, 16 at most. An entry is a native tool (`read`, `grep`, `glob`,
  `fetch`, `write`, `edit`, `bash`), an MCP tool `mcp:<server>/<tool>` the persona holds, or `workflow:<id>` of a
  callable workflow that allows the workflow's
  persona. The approved version is the grant; a workflow tool still needs the persona's execute right at
  each call. The proposal names every tool and marks those able to act outside;
- `max_turns` from 1 to 20, plus `max_output_tokens` and `timeout_s`. The model is told how many turns
  remain, and the last request offers no tool;
- an optional `result`: a closed object schema. Later steps read `<step>.answer` (text) when there is none,
  and `<step>.result.<field>`, typed, when there is one.

## 7. Calls between personas and workflows

- **A persona's call waits for the run**, for at most the workflow's `limits.allowance_s` and never more
  than 30 minutes. It answers `{state, outputs, failure_cause?}`, or `{state: "running", run_id}` for a run
  still going, which continues. A call in the background, whose result would wake the persona later, is
  planned.
- **Every call carries a request id**: the session's id and the model's tool-call id. A turn replayed
  after a restart reaches the same run instead of starting a second one.
- **Callable workflows reach a persona as tools, by a pin or by a search; the grant decides, never the
  pin** ([ADR 0034](../../adr/0034-workflows-as-persona-tools.md)). A persona that may call at least one
  workflow gets:
  - one tool per workflow pinned for it, with the workflow's description and input schema;
  - `workflow_search {query?}`: the others it may call, 20 per answer at most;
  - `workflow_call {workflow, arguments}`.

  The set is fixed when a session starts, and a withdrawn grant is refused at the call. A call without a
  grant and a call to an unknown workflow get the same error, so a persona never learns what another may
  call.
- **A workflow calling a workflow** always waits, and releases its worker meanwhile. Creating the child and
  parking the parent are one transaction. The child has its own allowance. A sixth level and a circle are
  refused. After 7 days the wait expires, and the child is asked to stop.

## 8. Limits, failures, cancellation

**Allowance.** Each run has an execution allowance that counts the time of its steps only. Time in the
queue, waiting for a question, a date or a child, and host downtime do not count. What remains is saved with
each checkpoint. A run without any left ends `timed_out`.

**Questions** expire 24 hours after creation. Expiry grants nothing: the run takes `on_refused`.

**A failed step ends the run.** Retries and a branch taken on failure are planned.

**Invalid workflow.** Counted per workflow, in the order runs finish:

| Run | Effect on the count |
| --- | --- |
| failed or timed out | plus one; the third in a row makes the workflow invalid and records one incident, in the same transaction |
| succeeded | back to zero |
| cancelled, refused for a withdrawn right, or an outside service that does not answer (an MCP server, a model, a `fetch` whose host is not found, refuses, cuts, times out or answers 429, 502, 503 or 504) | none |

**Cancellation**, by the owner alone, happens between steps. A call already sent is not cut. A pending question
is withdrawn, and a called workflow is asked to stop.

```mermaid
stateDiagram-v2
    [*] --> Queued: admitted or called
    [*] --> Held: workflow invalid or persona paused
    Held --> Queued: persona resumed
    Queued --> Running: worker claims it
    Running --> Running: step done, checkpoint
    Running --> Queued: claim expired
    Running --> Waiting: question, date or called workflow
    Waiting --> Queued: the wait ended
    Running --> Succeeded: last step done
    Running --> Failed: a step failed
    Running --> TimedOut: no allowance left
    Running --> Stopped: outcome of a call unknown
    Running --> Cancelled: between two steps
    Queued --> Cancelled
    Waiting --> Cancelled: question withdrawn
    Succeeded --> [*]
    Failed --> [*]
    TimedOut --> [*]
    Stopped --> [*]
    Cancelled --> [*]
```

**A `schedule` step** parks the same run until a date, with its claim released and its allowance kept. The
deadline and the waiting state are saved together, so an overdue wait is resumed after a restart. A paused
workflow or persona defers the wake.

## 9. Run history and measurements

The history keeps each step's result and duration, and for a decision the branch taken and the token
counts the provider reported. The detail is erased after 30 days by default
([ADR 0035](../../adr/0035-run-retention.md)). No cost is computed.

Every database transaction and the writer's queue delay are measured in tracing spans, so performance can be
read before anyone changes the storage.

## 10. Page reads

The page's routes are in [`web/routes.rs`](../../../crates/bosco/src/web/routes.rs). Only conversations have
a live stream. A list carries in its snapshot, as `watermark`, the last change-log sequence read there.
