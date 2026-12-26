# Entities: the databases and the central types

The schemas are read from the code, not from a live database.

| File | Who | Holds |
| --- | --- | --- |
| `<data>/withnav.db` | nav | sessions, permissions, memory |
| `<home>/data/personas/<id>.db` | Bosco | each persona's sessions (same session schema) |
| `<home>/data/assistant.db` | Bosco | sessions of `bosco ask` |
| `<home>/data/withnav.db` | Bosco | permissions, memory, learning ledger |
| `<home>/data/engine.db` | Bosco | the engine: definitions, events, runs, board, cards |
| `<home>/data/browser.db` | Bosco | pairing codes, browser sessions and devices, password account, OIDC provider |
| `<home>/data/extensions/<id>/data.sqlite` | Bosco | one extension's own tables, plus `_bosco_*` bookkeeping |

## Sessions

Schema: `migrate` in `crates/withnav-harness/src/session/store.rs`.

```mermaid
erDiagram
    sessions ||--o{ events : "replay log"
    sessions ||--o{ child_links : "parent"
    sessions ||--o| child_links : "child"
    child_links ||--o| completion_outbox : "result to deliver"
    sessions ||--o{ permission_outbox : "parent_id"
    sessions ||--o{ attachments : "session_id"
    sessions {
        string id PK
        string workspace
        string model
        string transcript "what the model sees"
        string checkpoint "compaction checkpoint"
        int last_seq "numbering continues on resume"
        string primary_agent
    }
    events {
        string session_id PK
        int seq PK
        string kind
        string envelope "JSON"
    }
    child_links {
        string child_id PK
        string parent_id FK
        string agent
        string goal
        string policy_snapshot
        string status
        string result_text
        string delivery
    }
    attachments {
        string id PK
        string session_id
        blob bytes
    }
    hidden_workspaces {
        string path PK
        string hidden_at
    }
```

`events` is the replay log clients subscribe to; `sessions.transcript` is what the model sees.
Neither is rebuilt from the other.

## Permissions and memory (`withnav.db`)

- `permission/store.rs`: `permission_rules` (action and resource globs; effect allow, ask or deny;
  scope global, project, agent or agent_workspace; origin always, manual or flow),
  `permission_decisions` (one row per decided call; a free read writes none), `validations`
  (validated skill and flow content hashes).
- `memory/store.rs`: `projects`, `project_aliases` (git common dir or path), `memory_groups`,
  `project_groups`, `session_projects` (one active project per session),
  `membership_changes`, `memory_items`, `memory_versions` (triggers refuse UPDATE and DELETE;
  only forgetting a source and erasing Bosco's own items lift them).
- Bosco only, `crates/assistant/src/learning/ledger.rs`: `learning_conversations`,
  `learning_calls`, `learning_state`.

## Bosco's engine (`engine.db`)

Numbered SQL files in `crates/assistant-engine/src/store/migrations/`, registered in `mod.rs`
(a registered one is never edited; `PRAGMA user_version` tracks them). The main relations follow;
`workflow`, `persona` and `extension` point at `definition_version`.

```mermaid
erDiagram
    definition_version ||--o{ grant_right : ""
    definition_version ||--o{ definition_change : ""
    definition_version ||--o| workflow : "active"
    definition_version ||--o| persona : "active"
    persona ||--o{ workflow : ""
    source ||--o{ event : ""
    workflow ||--o{ subscription : ""
    event ||--o{ run : ""
    workflow ||--o{ run : ""
    run ||--o{ run : "parent"
    run ||--o{ effect : ""
    effect ||--o| effect_checkpoint : ""
    run ||--o{ node_result : ""
    run ||--o{ agent_call : ""
    run ||--o| run_schedule : "parked until due_ms"
    run ||--o{ output : ""
    run ||--o{ card : "a step asks"
    definition_change ||--o{ card : "a change asks"
    card ||--o| card_withdrawal : ""
```

```mermaid
erDiagram
    task ||--o{ task : "parent"
    task ||--o{ delegation_attempt : ""
    delegation_attempt ||--o{ delegation_attempt_call : ""
    task ||--o| dispatcher_reservation : ""
    task ||--o{ task_dependency : ""
    task ||--o{ waiting_task_key : ""
    task ||--o{ task_receipt : ""
    task ||--o{ mission : "last task"
    timer ||--o{ timer_notice : ""
    source ||--o| mail_intake : ""
    source ||--o{ mail_intake_message : ""
```

Also: `workflow_call` and `nested_call` (a run calling another), `seen_key`, `kept_display`,
`setting` and `change_log`, the extension tables (`extension`, `extension_file`,
`extension_proposal`, `extension_action`, `extension_answer`, `extension_waiver`,
`extension_message`), mail screening and extraction, and run retention.

## Central types

| Type | File | Role |
| --- | --- | --- |
| `EventEnvelope` | `withnav-client-api/src/event.rs` | the event on the wire; SSE `id:` is its `seq` |
| `SessionId` (a `Ulid`) | `withnav-harness/src/session/service.rs` | session identity |
| `AgentState` | `withnav-harness/src/agent/actor.rs` | where the agent stands |
| `Question` | `withnav-harness/src/agent/question.rs` | what a yielded agent waits for: a text or a choice, a secret, a permission |
| `Verdict`, `Decision` | `withnav-harness/src/permission/decide.rs` | run, deny or ask, plus a trace |
| `TaskState`, `Actor`, `may_transition` | `assistant-core/src/kanban.rs` | the board's pure transition table |
| `RunState`, `run_transition` | `assistant-core/src/execution.rs` | a workflow run's states |
| `EffectState`, `effect_transition` | `assistant-core/src/execution.rs` | an external call's states |
| `CardState` | `assistant-engine/src/cards/mod.rs` | an authorization card's states |
