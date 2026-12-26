# States: the machines the code actually runs

Every diagram below is a transcription of a pure function read in the source file cited; the
transitions not drawn are the ones the function returns `None`/`false` for.

## Task (kanban) — `assistant-core/src/kanban.rs:199` `may_transition(actor, from, to)`

```mermaid
stateDiagram-v2
    [*] --> Todo
    Todo --> Running : Dispatcher
    Todo --> Done : Workflow, own task only (may_transition_as, kanban.rs:243)
    Todo --> Cancelled : SuggestionExpiry (expired suggestion) or Creator
    Running --> Blocked : AssignedPersona | Recovery
    Running --> Failure : AssignedPersona | System
    Running --> Done : AssignedPersona
    Running --> Waiting : AssignedPersona
    Running --> Todo : Recovery
    Running --> Cancelled : Creator
    Waiting --> Done : Workflow | Persona | AssignedPersona
    Waiting --> Todo : Workflow | Persona | AssignedPersona
    Waiting --> Cancelled : Creator
    Blocked --> Todo : System | Coordinator
    Blocked --> Cancelled : Creator
    Failure --> Todo : Coordinator
    Owner --> Cancelled : Owner may move anywhere except to Running (kanban.rs:205)
```

Rules around the diagram: `from == to` is never a transition; the Owner actor may reach any state
except Running; `may_claim` (kanban.rs:230) lets the Dispatcher claim `todo` and `failure`
directly to running, so a failed task never waits in `todo` where the automatic dispatcher could
pick it up before the owner confirms (observed 2026-12-20, comment at kanban.rs:227). Creation is
governed separately by `may_create` (kanban.rs:143): suggestions only for the Owner, incidents
only from watchdog/effect-recovery/workflow-failure creators assigned to the coordinator.

## Workflow run — `assistant-core/src/execution.rs:121` `run_transition(state, event)`

```mermaid
stateDiagram-v2
    [*] --> Held
    Held --> Queued : Release
    Queued --> Running : Claim
    Running --> Running : Checkpoint
    Running --> Queued : Reclaim
    Running --> Waiting : Wait
    Waiting --> Queued : Resume
    Running --> Succeeded : Succeed
    Running --> Failed : Fail
    Running --> TimedOut : TimeOut
    Running --> Stopped : OutcomeUnknown
    Running --> Cancelled : Cancel
    Waiting --> Cancelled : Cancel
    Held --> Stopped : Restore (db restored from backup)
    Queued --> Stopped : Restore
    Running --> Stopped : Restore
    Waiting --> Stopped : Restore
```

`Restore` is the interesting event: after a backup restore, old side effects may already exist,
so every live run is parked as `Stopped` rather than trusted.

## Dispatched effect — `assistant-core/src/execution.rs:61` `effect_transition(class, state, event)`

```mermaid
stateDiagram-v2
    [*] --> Intent
    Intent --> Dispatching : GuardAllowed
    Intent --> Refused : GuardRefused
    Dispatching --> Sent : Sent
    Dispatching --> Failed : DefiniteFailure
    Dispatching --> Unknown : Doubt, class = NonIdempotent
    Dispatching --> Intent : RetryDoubt, class = Read | Idempotent
    Dispatching --> Sent : Verified(ConfirmedSent), class = Verifiable
    Dispatching --> Failed : Verified(ConfirmedNotSent), class = Verifiable
    Dispatching --> Unknown : Verified(Inconclusive), class = Verifiable
    Failed --> Intent : RetryAllowed
```

The class is persisted at dispatch; recovery must reuse it, not a newly supplied value
(comment at execution.rs:59-60). `EffectClass::on_doubt` (execution.rs:21) maps the class to
the recovery policy: Read/Idempotent → retry with guard, Verifiable → verify, NonIdempotent →
stop unknown.

## Card (authorization request) — `assistant-engine/src/cards/mod.rs:79` `CardState`

```mermaid
stateDiagram-v2
    [*] --> Pending
    Pending --> Approved : answer, option chosen
    Pending --> Refused : owner refuses
    Pending --> Expired : deadline passes (counts as a refusal)
    Pending --> Withdrawn : replaced by a new card
    Approved --> [*]
    Refused --> [*]
    Expired --> [*]
    Withdrawn --> [*]
```

An answer is accepted at most once (`AnswerOutcome::AlreadyAnswered`), only with the card's
64-hex `binding` (`Changed` otherwise), and an approved card is applied at most once
(`card.sql` CHECKs). Surfaces: `telegram` or `web`.

## nav session and turn — `withnav-harness`

Session lifecycle (`session/service.rs:73`): `Active` → `Stopping` (teardown started; new commands
and subscriptions rejected; the runtime task's interrupted-turn events are sequenced before the
`session.end` fence).

Agent state (`agent/actor.rs:23`): `Idle → Running → Idle` per turn; a turn that stops on an `ask`
or a gated tool call ends `Yielded` (`agent/loop.rs:642`) and waits for exactly one typed answer —
never user text (`PendingInteraction`, actor.rs:33-49). `Stopped` marks the actor after the
process ended with a call unfinished; the model later reads
`"interrupted: the session ended before this call finished; it may not have run"` (actor.rs:19).

Bosco's page-level turn state (`assistant/src/restart.rs:20`): `Working` (a turn is running) or
`WaitingForYou` (stopped on a question or a permission card; a restart abandons it).

## Proposed test (not written, per the mission)

`may_transition` is a pure function over `(Actor, TaskState, TaskState)` with an exhaustive test
suite at `assistant-core/src/kanban.rs:328-497`. A schema-vs-code test would enumerate every
`(actor, from, to)` triple, call `may_transition`, and compare against the transitions drawn in
the first diagram of this page (parsed from this file), so the diagram cannot silently drift from
the code. Same shape applies to `run_transition` and `effect_transition`.

Sources: `crates/assistant-core/src/kanban.rs`, `crates/assistant-core/src/execution.rs`,
`crates/assistant-engine/src/cards/mod.rs`, `crates/assistant-engine/src/store/migrations/card.sql`,
`crates/withnav-harness/src/session/service.rs`, `crates/withnav-harness/src/agent/actor.rs`,
`crates/withnav-harness/src/agent/loop.rs`, `crates/assistant/src/restart.rs`.
