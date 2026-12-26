# Entities: the databases and the central types

Two SQLite databases exist. `withnav.db` belongs to `nav serve` (one per data directory, ADR 0041);
Bosco's engine keeps its own store under its home. The schemas below are read from the code, not
from a live database.

## `withnav.db` — the session database

Schema: `crates/withnav-harness/src/session/store.rs:1987-2052` (plus later `ALTER`s in the same
function). Tables:

```mermaid
erDiagram
    sessions ||--o{ events : "replay log, PK (session_id, seq)"
    sessions ||--o{ child_links : "parent FK, cascade"
    sessions ||--o{ attachments : "image/message bytes"
    child_links ||--|| completion_outbox : "one per child"
    sessions ||--o{ permission_outbox : "parent id + request id"
    hidden_workspaces {
        string path PK
        string hidden_at
    }
    sessions {
        string id PK "ULID"
        string workspace
        string model
        string transcript "what the model sees"
        string checkpoint "compaction checkpoint"
        int last_seq "event numbering continues on resume"
        string primary_agent
    }
    events {
        string session_id FK
        int seq
        string kind
        string envelope "JSON"
    }
    child_links {
        string parent_id FK
        string child_id PK
        string agent
        string goal
        string policy_snapshot
        string status
        string result_text
    }
    attachments {
        string id PK
        string session_id
        blob bytes
    }
```

Two records of one conversation, neither rebuilt from the other: `events` is the replay log
clients subscribe to; `sessions.transcript` is what the model sees. A resume loads the transcript
and continues the event numbering from `last_seq`. A tool call with no result when the process
stopped is settled as `interrupted` and never run again (`agent/actor.rs:19`).

The permission store (`permission/store.rs:115-173`) and the memory register
(`memory/store.rs:191-247`) live in the same database with their own connections:

- `permission_rules` (action/resource globs, effect allow|ask|deny, scope
  global|project|agent|agent_workspace, origin always|manual|flow),
  `permission_decisions` (one row per *decided* call — a free read inside the readable roots
  writes no row, `decide.rs:181-185`), `validations` (validated skill/flow content hashes).
- Memory: `projects`, `project_aliases` (git common dir or path), `memory_groups`,
  `project_groups`, `session_projects` (one active project per session, enforced by a partial
  unique index), `membership_changes`, `memory_items` and append-only `memory_versions` — two
  triggers abort any UPDATE or DELETE on versions.

## Bosco's engine store

`crates/assistant-engine/src/store/migrations/` holds ~40 numbered, never-edited SQL files
(registered migrations; `PRAGMA user_version` tracks them). The central tables:

- `task` (`migrations/task.sql`): the kanban. `state` CHECK-constrained to
  `todo|running|waiting|blocked|done|failure|cancelled`; `kind` task|suggestion|incident;
  creator/assignee kinds; `lock_owner`+`last_lock_generation` for claim locks; `revision` for
  optimistic concurrency; CHECKs tie incident kind to watchdog/recovery creators and terminal
  states to `ever_terminal`.
- `run` + `run_schedule` (`run_schedule.sql`): a workflow run; a parked schedule step persists
  its `due_ms` so a restart still wakes the run once, at or after that instant.
- `card` (`card.sql`): an authorization request — idempotent by `request_id`, answered at most
  once, approval applied at most once, `binding` is a 64-hex hash, state
  `pending|approved|refused|expired|withdrawn`, surface `telegram|web`.
- Around them: `event`/`admission` (event intake with content hashes and a watermark),
  `workflow`/`subscription`/`definition_version`, `effect`/`effect_checkpoint`/`node_result`
  (effects with durable checkpoints), `dispatcher_reservation`, `delegation_attempt`,
  `extension*`, `mail_intake*`, `run_retention`, `seen_key`.

## Central types

| Type | Crate, file | Role |
| --- | --- | --- |
| `EventEnvelope` | `withnav-client-api/src/event.rs` | the one event type on the wire/SSE; `id:` = `seq` |
| `SessionId` = `Ulid` | `withnav-harness/src/session/service.rs:69` | session identity on the wire and in the registry |
| `AgentState` | `withnav-harness/src/agent/actor.rs:23` | `Idle \| Running \| Yielded \| Stopped` |
| `PendingInteraction` | `agent/actor.rs:33` | `Ask` or `Permission` — what a yielded actor waits for |
| `Verdict` / `Decision` | `withnav-harness/src/permission/decide.rs:151` | `Run{approved_by} \| Deny \| AskCaptain`, plus a trace |
| `TaskState`, `Actor`, `may_transition` | `assistant-core/src/kanban.rs:102,181,199` | the kanban's pure transition table |
| `RunState`, `run_transition` | `assistant-core/src/execution.rs:92,121` | a workflow run's pure state machine |
| `EffectState`, `effect_transition` | `assistant-core/src/execution.rs:38,61` | a dispatched effect's recovery machine |
| `CardState` | `assistant-engine/src/cards/mod.rs:79` | `Pending \| Approved \| Refused \| Expired \| Withdrawn` |
| `TurnState` | `assistant/src/restart.rs:20` | `Working \| WaitingForYou` — what the page shows before a restart |

Sources: files and lines cited above; table lists from `docs/architecture/` reading of
`session/store.rs`, `permission/store.rs`, `memory/store.rs`, `store/migrations/*.sql`.
