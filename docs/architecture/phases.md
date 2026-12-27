# Phases: the sequences that run

Each diagram cites the code it was read from. Event names are the wire kinds of
`crates/withnav-client-api/src/event.rs`.

## A nav turn (client → model → client)

Sources: `src/server/routes.rs`, `crates/withnav-harness/src/bus/runtime.rs` (`runtime_loop`),
`agent/loop.rs`.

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

A step whose request is over its budget returns to the runtime, which compacts and carries the same
turn on. A tool call that needs the Captain ends the run as yielded and waits for a typed answer.

## A permission decision

`run` in `crates/withnav-harness/src/permission/decide.rs`; the order is that of
[ADR 0015](../adr/0015-permission-rules-and-instinct-flow.md). Unreadable rules ask the Captain
(except under yolo). In Bosco, the persona's grants are checked by a host gate as well.

```mermaid
flowchart TD
    call["tool call"] --> yolo{"yolo?"}
    yolo -- yes --> run["run"]
    yolo -- no --> deny{"written deny rule?"}
    deny -- yes --> no["deny"]
    deny -- no --> cred{"credential or unresolved path?"}
    cred -- yes --> ask["ask the Captain"]
    cred -- no --> prot{"WithNav's own config, database or flows?"}
    prot -- "yes, protected check fails" --> ask
    prot -- "no, or check passes" --> doom{"same call 3 times in a row?"}
    doom -- "yes, loop deny rule" --> no
    doom -- "yes, no allow rule, no bypass" --> ask
    doom -- "no, or let through" --> free{"read inside readable roots, or temp write with no ask rule?"}
    free -- yes --> run
    free -- no --> bypass{"bypass?"}
    bypass -- yes --> run
    bypass -- no --> allow{"allow rule or validated skill, and not bash?"}
    allow -- yes --> run
    allow -- no --> flow["permission flow"]
    flow -- allow --> run
    flow -- deny --> no
    flow -- "ask, or no decision" --> ask
    flow -- "no decision, rule says allow" --> run
```

A free read writes no row in `permission_decisions`; decided calls record who approved them
(`yolo`, `rule`, `bypass`, `flow`, `validation`).

## An automatic task (Bosco board)

Sources: `assistant/src/web/serve.rs` (`run_auto_tasks`), `engine/delegation.rs`,
`store/kanban/delegation.rs`.

```mermaid
sequenceDiagram
    participant D as dispatcher loop
    participant T as task row
    participant P as persona session
    D->>T: todo → running, with a lock and a generation
    D->>P: run a turn on the task
    P-->>D: turn ends
    D->>T: running → done, blocked, failure or cancelled
    Note over T: a lock that expires fails the task (System)
    Note over T: an interrupted attempt with calls of unknown outcome opens a watchdog incident for the Coordinator
```

The store checks `may_transition` and the lock generation before closing, so a stale session
cannot write.

## A workflow run

Sources: `store/admission/`, `store/claim/`, `store/effects/`, `store/cards/`,
`workers/drive/`.

```mermaid
sequenceDiagram
    participant S as event source
    participant E as engine store
    participant W as worker
    participant C as card / schedule
    S->>E: event
    E->>E: deduplicate, then insert event and runs (queued or held)
    W->>E: claim a queued run
    loop steps
        W->>E: record the effect as dispatching
        W->>W: make the call
        W->>E: record sent, failed, refused or unknown, and the next step
        alt needs the owner
            W->>C: pending card, run waiting
            C-->>E: answer or expiry, run queued again
        else schedule step
            W->>C: run_schedule.due_ms, run waiting
            C-->>E: due, run queued again
        end
    end
    W->>E: succeeded, failed, timed_out or cancelled
```

## An extension button

Sources: `assistant/src/extensions/` (`press.rs`, `acting.rs`), `store/extension_actions.rs`.

```mermaid
sequenceDiagram
    participant O as owner (page)
    participant X as extensions
    participant N as bosco-n1-worker
    participant E as engine store
    participant R as outside service
    O->>X: press (call id, version of the page shown)
    X->>N: run the button's program
    N->>X: asks to send a request
    alt no agreement and no standing waiver
        X->>E: keep the question (24 h), survives a restart
        X-->>O: ask first, nothing sent
        O->>X: answer it (dialog, or Aujourd'hui)
        X->>N: run the program again, same gate
        N->>X: the same request, byte for byte, else asked again
    end
    X->>E: write it as sent (refused if this press already sent one)
    X->>R: send once
    R-->>X: answer, or nothing
    X->>E: done or error (unknown stays sent)
    X-->>O: received, refused or unknown
```

## An outside-agent request

Sources: `assistant/src/agent_work.rs`, `agent_asks.rs`, `acp/`.

```mermaid
sequenceDiagram
    participant C as Coordinator
    participant W as agent_delegate
    participant T as board task
    participant A as agent process (ACP)
    participant O as owner
    C->>W: agent id and goal
    W->>W: granted, declared, enabled, ready?
    W->>T: running task with a lock
    W-->>C: returns at once
    W->>A: one process, one session, one prompt
    opt permission question
        A->>W: request
        W->>O: card (page or Telegram)
        O-->>A: answer, or refusal at the deadline
    end
    A-->>W: end
    W->>T: done, failure or cancelled
```

The goal and the owner's words of that turn are all the agent gets; nothing is retried.

## After a stop

**nav** (`session/service.rs`, `agent/actor.rs`): resuming a session loads the transcript and the
checkpoint and continues the event numbering from `last_seq`. A pending `ask` is waiting again. Any
other call without a result, including one held for a permission, is settled as `interrupted` and
never run. Clients resume the SSE stream with `Last-Event-ID`.

**Bosco** (`store/claim/`, `store/kanban/delegation.rs`): a run whose claim expired is taken over.
A read or idempotent call in flight is retried, any other becomes `unknown`, the run `stopped`, and an
incident is opened. Running delegated tasks fail.

## Backup and restore

Sources: `assistant/src/backup.rs`, `restore.rs`, `restored.rs`, `store/restored.rs`
([ADR 0040](../adr/0040-automatic-backups.md)).

```mermaid
sequenceDiagram
    participant B as bosco backup
    participant R as bosco restore
    participant H as new home
    participant S as first bosco serve
    B->>B: copy every database consistently, then the files, then write the manifest
    R->>R: check the manifest (size, SHA-256, schema version)
    R->>H: mark as restored, write the files
    R->>H: sign browsers out, move conversations, rewrite permission rules
    S->>H: mark present?
    alt the home was not used since the backup
        S->>S: stop unfinished runs, skip missed occurrences
    else it already served (older release)
        S->>S: stop nothing, open an incident for the owner
    end
    S->>H: remove the mark
```
