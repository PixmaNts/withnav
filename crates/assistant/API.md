# Assistant HTTP API

The assistant owns `data/work.db`; this API is independent of the WithNav chat API. All `/v1/*`
routes require `Authorization: Bearer <token>`. `ASSISTANT_TOKEN` must be set to at least 32
visible ASCII characters before starting `assistant --home <dir> serve`. Treat it as a secret;
generate it with a cryptographic random source, never place it in a URL, and use a private
network or TLS-terminating authenticated proxy for remote access. The default listener is
`127.0.0.1:8711`; `--listen <address:port>` selects another interface. There is no pairing or
TLS in this API. Static assets are public but contain no data.

Times are UTC Unix **milliseconds** unless specified otherwise. Fields with `?` are nullable.
IDs are opaque strings. JSON shown below is the complete top-level shape; nested types follow.

## Reads

| Endpoint | Response |
| --- | --- |
| `GET /v1/today` | `{needs_you: WorkItem[], decisions: Decision[], team: WorkItem[], suggestions: Suggestion[], activities: Activity[], done_recently: WorkItem[], health: SourceHealth[]}` |
| `GET /v1/work?status=open\|done\|all` | `{items: WorkItem[], counts: {open: number, done: number, all: number}}`; default `open`, counts and list derived from the same snapshot |
| `GET /v1/work/{id}` | `{item: WorkItem, evidence: Evidence[], handoffs: Handoff[], decisions: Decision[], suggestions: Suggestion[], reminders: Reminder[]}` |
| `GET /v1/workflows` | `{workflows: Workflow[]}` |
| `GET /v1/workflows/{id}` | `{workflow: Workflow, versions: WorkflowVersion[], runs: WorkflowRun[]}` |
| `GET /v1/team` | `{personas: Persona[], items: WorkItem[], workflows: Workflow[]}` |
| `GET /v1/sources` | `{sources: SourceHealth[]}` |

`today.health` includes both healthy and unchecked sources: distinguish them by `status`, never
interpret `unchecked` as an empty source. Today’s `activities` includes routine entries; clients
may hide them using `routine`. `done_recently` contains up to four items.

## Commands

| Endpoint | Body | Response |
| --- | --- | --- |
| `POST /v1/decisions/{id}/answer` | `{answer: string}` | Updated `Decision`, `answered_via: "web"` |
| `POST /v1/work/{id}/complete` | `{status: "done" \| "paid"}` | `{id: undo_token, expires_at: number}` |
| `POST /v1/suggestions/{id}/hide` | empty | `{id: undo_token, expires_at: number}` |
| `POST /v1/undo/{undo_token}` | empty | `{ok: true}` |

Only a pending decision accepts one of its listed options. The first valid answer wins across
connections; later answers return `409 stale` without changing it. Completion cancels pending
reminders. Undo is single-use for ten seconds and may also be refused if related state changed;
it cannot restore an expired suggestion or an already-due reminder. Expiring a suggestion never
closes its watch. Later evidence can be added to a completed item without reopening it.
Answering a workflow-owned decision also resolves its permitted local effect atomically. Other
decisions only record the answer. Neither kind pays a bill or repairs a service; use the separate
completion command when the owner marks an item done.

## Live updates

`GET /v1/events` returns `text/event-stream` using the same bearer authentication. Native browser
`EventSource` cannot attach an Authorization header: use authenticated `fetch` streaming and a
client-side SSE decoder. Each frame carries the durable sequence in `id`, the change kind in
`event`, and JSON `data`: `{seq, kind, entity_id, at, data}`. On reconnect send the last received
sequence in `Last-Event-ID`; replay is exclusive, ordered and crosses server restarts. With no
header the entire history is replayed; a sequence ahead of the log is rejected with `400 invalid`.
The stream polls the database and sends keepalives. It can
end on a database error; reconnect and resume. Change data are invalidation hints: re-read the
affected query. Events are not pruned by this MVP.

Kinds are `persona.created`, `item.created`, `item.updated`, `item.completed`, `item.undone`,
`evidence.created`, `handoff.created`, `decision.created`, `decision.answered`,
`decision.withdrawn`, `suggestion.created`, `suggestion.hidden`, `suggestion.expired`,
`suggestion.undone`, `activity.created`, `workflow.created`, `workflow.updated`,
`workflow_version.created`, `workflow.activated`, `run.created`, `run.updated`,
`reminder.created`, `reminder.cancelled`, `reminder.restored`, `reminder.fired`,
`undo.created`, and `source.changed`. The server records reminders as due; no channel is sent.

## JSON types

```text
Persona {id, name, role, topic, may: string[], asks_first: string[]}
WorkItem {id, title, kind?, status, persona_id, next_actor, waiting_for, why, due_at?, facts: JSON, workflow_id?, created_at}
Evidence {id, item_id, kind, label, reference, at}
Handoff {id, item_id, actor, description, at}
Decision {id, item_id, persona_id, kind, title, context, evidence_refs: string[], options: string[], status, answer?, answered_via?, answered_at?, withdrawn_reason?, created_at}
Suggestion {id, item_id, title, context, expires_at, status, created_at}
Activity {id, item_id?, persona_id?, description, routine: boolean, at}
Workflow {id, name, persona_id, status, current_version?, problem?}
WorkflowVersion {id, workflow_id, version, definition: JSON, definition_text?, diff, test_cases: JSON, permission_delta: string[], permissions?: string[], granted: boolean, created_at}
WorkflowRun {id, workflow_id, version, status, path: JSON, item_id?, created_item_id?, changed_item_id?, started_at, finished_at?}
Reminder {id, item_id, due_at, status, message, fired_at?}
SourceHealth {source, status, checked_at, last_ok_at?, error?}
```

`SourceHealth` timestamps are RFC 3339 strings, not milliseconds. Source states are `ok` and
`unchecked`. Decisions are `pending`, `answered` or `withdrawn`; suggestions are `active`,
`hidden` or `expired`; reminders are `pending`, `fired` or `cancelled`. Item `done` and `paid`
are closed; other nonempty statuses are open. `next_actor: "owner"` places an open item in
`needs_you`. Decision `evidence_refs` contain evidence IDs from the linked item detail.

## Errors

Domain errors are JSON `{error: code}`: `401 unauthorized`, `400 invalid`, `404 not_found`,
`409 stale`, `409 undo_expired`, `500 internal`. Axum may return a plain-text `400`, `415`,
`422` or `405` for malformed HTTP, content type, JSON or method before domain handling.
Unknown `/v1` routes return `404`, never the application page. Authentication is not a sandbox.

## Local fixtures

```sh
cargo run -p assistant -- --home /absolute/path/to/fresh-demo seed demo
# Substitute `worst-case` or `empty`; each requires its own fresh home.
ASSISTANT_TOKEN=<secret-of-at-least-32-visible-characters> \
  cargo run -p assistant -- --home /absolute/path/to/fresh-demo serve
```

The seed command refuses any nonempty home and configures an empty local fixture mailbox. It never
opens a real mailbox or calls a model. A pass can later change fixture source health and add a
local digest activity; no Telegram, autonomous workflow dispatch or notification delivery is
configured.

## Workflow runtime status

The crate contains a local invoice-runtime building block, but the HTTP commands above do not
start or periodically resume it. Existing workflow reads return stored records only. There are no
HTTP routes for drafting, testing, granting, or activating definitions. Authenticated answers to
workflow-owned decisions resolve their local effects; observe the resulting events or re-read the
work item. The draft inspector's structural check is not a scenario replay or an authorization grant.
