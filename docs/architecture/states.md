# States: the machines the code runs

Two kinds of source: a pure function (the task board), and the states the store actually writes in
SQL (runs, effects, cards and the rest). Each section says which.

## Task (board) — `may_transition`, `may_claim`, `may_transition_as` in `assistant-core/src/kanban.rs`

The labels are the actors allowed to make the move. The **Owner may also move any state to any
other except `Running`** (not drawn).

```mermaid
stateDiagram-v2
    [*] --> Todo
    [*] --> Waiting : created by a workflow
    Todo --> Running : Dispatcher
    Todo --> Done : Workflow, on its own task
    Todo --> Cancelled : SuggestionExpiry, Creator
    Running --> Blocked : AssignedPersona, Recovery
    Running --> Failure : AssignedPersona, System
    Running --> Done : AssignedPersona
    Running --> Waiting : AssignedPersona
    Running --> Todo : Recovery
    Running --> Cancelled : Creator
    Waiting --> Done : Workflow, Persona, AssignedPersona
    Waiting --> Todo : Workflow, Persona, AssignedPersona
    Waiting --> Cancelled : Creator
    Blocked --> Todo : System, Coordinator
    Blocked --> Cancelled : Creator
    Failure --> Todo : Coordinator
    Failure --> Running : Dispatcher (relaunch confirmed by the owner)
```

`Failure --> Running` comes from `may_claim`: a failed task never waits in `todo`, where the
automatic dispatcher could take it before the owner confirms. `may_create` restricts creation:
suggestions go to the owner; incidents come only from the watchdog, effect recovery or a workflow
failure.

## Workflow run — the SQL writes in `assistant-engine/src/store/`

```mermaid
stateDiagram-v2
    [*] --> held : event admitted, workflow or persona not ready
    [*] --> queued : event admitted
    held --> queued : persona resumed (persona.rs)
    queued --> running : claimed (claim/)
    running --> queued : claim released or expired
    running --> waiting : card, call or schedule (cards/)
    waiting --> queued : card answered or expired, call ended, time due
    running --> succeeded : runs/
    running --> failed : runs/
    running --> timed_out : runs/
    running --> cancelled : runs/
    running --> stopped : outcome of a call unknown (effects.rs)
    held --> cancelled : cancel.rs
    queued --> cancelled : cancel.rs
    waiting --> cancelled : cancel.rs
    held --> stopped : restored home
    queued --> stopped : restored home
    running --> stopped : restored home
    waiting --> stopped : restored home
```

A cancel of a run that a worker holds, or with a call in doubt, only sets `cancel_requested`.
## External call of a run (effect) — the SQL writes in `store/effects.rs`, `claim/`, `restored.rs`

```mermaid
stateDiagram-v2
    [*] --> dispatching : written before the call leaves
    dispatching --> sent : answered
    dispatching --> failed : definite failure, or a read in a restored home
    dispatching --> refused : refused
    dispatching --> unknown : outcome unknown
    dispatching --> intent : recovery of a read or idempotent call
    intent --> dispatching : sent again
```

Recovery uses the class stored with the effect (`Store::reclaim_expired`): a read or idempotent call
is sent again, a non-idempotent one ends `unknown` with an incident.

## Card (authorization request) — `store/cards/`

```mermaid
stateDiagram-v2
    [*] --> pending
    pending --> approved : an option is chosen
    pending --> refused : the owner refuses
    pending --> expired : deadline passed
    pending --> withdrawn : replaced, stale base, invalidated, run cancelled
```

A card takes one answer, only with the `binding` the surface showed (`Changed` otherwise), from
`telegram` or `web`. An approval is applied at most once.

## Proposal — `store/proposals.rs`, `assistant/src/proposals.rs`

```mermaid
stateDiagram-v2
    [*] --> open
    open --> accepted : the owner accepts and it is applied
    open --> refused : the owner refuses
    open --> replaced : a newer proposal for the same thing, or one that names it
```

An answer names the version shown (`409 proposal_changed` otherwise), and is applied once.

## nav session and turn — `withnav-harness`

A live session is `Active`, then `Stopping` while it is torn down (`session/service.rs`); new
commands and subscriptions are refused from then on.

The agent's state (`AgentState`, `agent/actor.rs`, written by `agent/loop.rs` and `bus/runtime.rs`):

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Running : turn starts
    Running --> Idle : done, interrupted, error
    Running --> Yielded : ask, permission, step budget spent
    Yielded --> Running : answer, decision or new message
    Idle --> Stopped : runtime ends
    Yielded --> Stopped : runtime ends
```

A pending `ask` is answered by the next user text. A pending permission is only approved by a typed
decision: user text instead settles the call as interrupted and follows as an ordinary message.
For Bosco's restart dialog, a persona's turn is `Working` or `WaitingForYou`
(`assistant/src/restart.rs`).

## Outside agent work — `assistant/src/agent_work.rs`, `engine/delegation.rs`

The work is a board task, created already running under a lock that the run renews.

```mermaid
stateDiagram-v2
    [*] --> running : agent_delegate
    running --> done : the agent finished with an answer
    running --> failure : refused, timed out, unknown, lock lost
    running --> cancelled : stop asked
```

## Extension — `extension.state`, `store/extensions.rs`

```mermaid
stateDiagram-v2
    [*] --> enabled : owner approves the card
    enabled --> suspended : taken out of service, with a reason
    suspended --> enabled : check passes, or new approval
    enabled --> removed : removal approved
    suspended --> removed : removal approved
    removed --> enabled : approved again
```

## Request sent by an extension's button — `store/extension_actions.rs`

```mermaid
stateDiagram-v2
    [*] --> sent : written before it leaves
    sent --> done : answered
    sent --> error : the other side reports a failure
    sent --> [*] : it never left, row deleted
```

A row left at `sent` reads as `Unknown` and is never sent again.

A redirection stays `sent`, with its status.

The question asked before it leaves (`extension_question`) waits until the owner ignores it, what
came of his « yes » is known, or it is 24 h old: a run that sent nothing and failed leaves it
waiting. One question per button and content: pressed again, it replaces the one before. A new
version, a removal or a restored home withdraws it. A press that carried a file that is no text
cannot be replayed after a restart: the owner is asked to drop the file again.

## Update — `Step` in `assistant/src/update/status.rs`, `apply.rs`

```mermaid
stateDiagram-v2
    [*] --> idle
    idle --> download
    download --> signature
    signature --> install
    install --> restart
    restart --> health
    health --> done
    download --> failed
    signature --> failed
    install --> failed
    restart --> failed : rolled back
    health --> failed : rolled back
    done --> download : next update
    failed --> download : retry
```

An in-progress step whose helper died is reported `stale`.

## Proposed test (not written)

Enumerate every `(actor, from, to)`, call `may_transition`, and compare with the first diagram
(plus the Owner rule), so the diagram cannot drift from the code.
