# Phases: the sequences that run

Each diagram cites the code it was read from. Event names are the wire kinds of
`crates/withnav-client-api/src/event.rs`.

## A nav turn (client → model → client)

Transcribed from `ARCHITECTURE.md` "Data flows" and checked against
`crates/withnav-harness/src/bus/runtime.rs:1683` (`runtime_loop`) and `agent/loop.rs`:

```mermaid
sequenceDiagram
    participant C as Client
    participant S as src/server/routes.rs
    participant V as session Service
    participant Q as bus Sequencer
    participant R as bus runtime
    participant A as run_agent (agent/loop.rs)
    participant M as ModelClient (withnav-provider)
    C->>S: POST /v1/sessions/{id}/messages
    S->>V: send (skill, images, secrets hidden)
    V->>Q: accept_command — gets a seq, is stored
    Q-->>C: SSE message.received
    Q->>R: inbox
    R->>A: start the turn
    loop each step
        A->>A: safe boundary, budget, image plan
        A->>M: chat_turn
        M-->>A: text, reasoning, tool-call deltas
        A->>A: decide, then run each tool call in turn
        A-->>R: AgentEvent
        R->>Q: publish
        Q-->>C: SSE llm.*, tool.*
    end
    R->>Q: turn.end
    Q-->>C: SSE turn.end
```

A step over its budget returns to the runtime, which compacts and carries the same turn on. A
tool call that needs the Captain ends the turn as `yielded` (`agent/loop.rs:642`): the actor goes
`Yielded` and waits for one typed answer; user text never resolves a permission (`actor.rs:33`).

## A permission decision

The pure core is `decide` over a `PermissionFlows` trait in
`crates/withnav-harness/src/permission/decide.rs`; the inputs are gathered by `lookup`
(decide.rs:306). Order as coded:

```mermaid
flowchart TD
    call["Tool call arrives (authorize.rs)"] --> yolo{"Control::Yolo?"}
    yolo -- yes --> run["Verdict::Run { approved_by: Yolo }"]
    yolo -- no --> floor["permission/floor.rs — protected config.json, withnav.db, global flows; literal bash references checked best effort"]
    floor -- Protected/NamesProtected --> protected["compiled-in protected check, asked once by the host"]
    protected -- refused --> deny1["Verdict::Deny"]
    protected -- passed --> rules
    floor -- none --> freeread{"read inside the readable roots?"}
    freeread -- yes --> unconstrained["runs; no decision row (Trace.unconstrained)"]
    freeread -- no --> rules["evaluate rules: most precise match wins; written deny is final"]
    rules --> deny{"deny rule?"}
    deny -- yes --> deny2["Verdict::Deny"]
    deny -- no --> allow{"allow rule?"}
    allow -- yes --> run2["Verdict::Run { approved_by: Rule }"]
    allow -- no --> flows["permission flows (instinct-flow) + skill/flow validations"]
    flows --> flowdeny{"flow denies?"}
    flowdeny -- yes --> deny3["Verdict::Deny { rule: None }"]
    flowdeny -- no --> doom{"DoomTracker: same call repeated past the threshold?"}
    doom -- yes, loop deny rule --> deny4["Verdict::Deny"]
    doom -- no --> ask["Verdict::AskCaptain + 'Always' rule proposals"]
    ask --> card["permission.requested event; turn yields; Captain answers once (y/a/n + deny message)"]
    card --> resolved["permission.resolved; held tool runs on allow, is denied/interrupted otherwise"]
```

The decision history is one row per *decided* call in `permission_decisions` (`permission/store.rs:128`),
with `approved_by` in `yolo|rule|bypass|flow|validation` (`decide.rs:121-139`).

## An automatic task (Bosco kanban)

```mermaid
sequenceDiagram
    participant D as Dispatcher (engine/store/claim)
    participant T as task row (state=todo)
    participant P as Assigned persona session
    participant W as Watchdog / recovery
    D->>T: may_claim: Dispatcher, todo→running, takes lock (lock_owner, generation)
    D->>P: start the persona's session with the task
    alt persona finishes
        P->>T: may_transition(AssignedPersona, running→done)
    else persona blocks
        P->>T: running→blocked (AssignedPersona | Recovery)
    else failure
        P->>T: running→failure (AssignedPersona | System)
    end
    W->>T: watchdog opens incident (kind=incident, creator=watchdog, may_create)
    W->>T: failure→todo only by Coordinator; todo→cancelled by SuggestionExpiry on expired suggestions
```

Storage re-checks `may_transition_as` (kanban `store/kanban/mod.rs:440`) with the task's creator
and atomically invalidates the lock when another actor moved a running task, so a stale session
cannot write or start an effect (comment at `kanban.rs:195-198`).

## A workflow run

```mermaid
sequenceDiagram
    participant E as Event (admission: source, content hash, watermark)
    participant M as engine admission (store/admission)
    participant R as run (RunState: held→queued→running)
    participant N as node execution (effects with checkpoints)
    participant C as card (authorization) / schedule park (run_schedule.due_ms)
    E->>M: admit (idempotent by content hash; seen_key)
    M->>R: create run, state=held; Release → queued
    R->>R: Claim → running (dispatcher_reservation)
    loop nodes
        R->>N: dispatch effect (effect_transition: intent→dispatching→sent)
        N-->>R: checkpoint persisted (effect_checkpoint)
        alt needs owner
            R->>C: card pending → answered once → applied once
        else schedule step
            R->>C: park with due_ms; a restart wakes at/after due_ms
        end
    end
    R->>R: Succeed/Fail/TimeOut → terminal; Cancel from running|waiting
    Note over R: Restore event parks every live run as Stopped (execution.rs:136)
```

## An extension button and an outside-agent request

- Extension action (`assistant-engine/src/extensions.rs:117` `ActionState`,
  `migrations/extension_action.sql`): a display button posts an action; the engine validates it
  against the definition version, runs it in `assistant-n1-worker` under limits (one bounded
  process, supervised start/stop), and records the answer (`extension_answer`).
- Outside agent (`crates/assistant/src/acp/`): one process in its own group, one session, one
  prompt; permission questions are relayed to the caller; everything bounded, never retried
  (`link.rs`, `session.rs`, `calls.rs`); the announced modes name the exact bypass ids (`mode.rs`).

## Reprise après un arrêt, sauvegarde et restauration

- nav: a resume loads `sessions.transcript` + checkpoint, continues `last_seq`, restores a pending
  `ask`; an unfinished tool call is settled `interrupted` and never re-run (`session/store.rs`,
  `agent/actor.rs:19`). The SSE subscription resumes from `Last-Event-ID` (`withnav-client/src/stream.rs`).
- Bosco: a crashed run's outcome is unknown → `Stopped` (`execution.rs:134`); a restored
  database parks all live runs (`Restore`, execution.rs:136). Backup/restore are whole-home
  operations: `crates/assistant/src/backup.rs:79` `backup(dirs, target)` and
  `restore.rs:45` `restore(backup_dir, home)`, exercised by `tests/host_backup.rs`,
  `host_restore.rs`, and the crash-driver tests named in the project's untouched-test list.

Sources: `ARCHITECTURE.md`, `crates/withnav-harness/src/bus/runtime.rs`, `agent/loop.rs`,
`agent/actor.rs`, `permission/decide.rs`, `permission/store.rs`, `session/store.rs`,
`crates/assistant-core/src/kanban.rs`, `crates/assistant-core/src/execution.rs`,
`crates/assistant-engine/src/store/migrations/{card,run_schedule,extension_action}.sql`,
`crates/assistant/src/acp/`, `crates/assistant/src/backup.rs`, `crates/assistant/src/restore.rs`.
