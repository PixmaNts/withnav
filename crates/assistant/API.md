# Assistant HTTP API

The assistant owns `data/work.db`; this API is independent of the WithNav chat API. Except for
pairing exchange, `/v1/*` routes require a valid browser session or `Authorization: Bearer <token>`.
`ASSISTANT_TOKEN` must still be set to at least 32 visible ASCII characters before `serve`. Generate
it with a cryptographic random source; never put it in a URL or give it to the browser. Static
assets are public but contain no data.

Times are UTC Unix **milliseconds** unless specified otherwise. Fields with `?` are nullable.
IDs are opaque strings. JSON shown below is the complete top-level shape; nested types follow.

## Browser sessions

Run `assistant --home <dir> pair` on the server and open the printed `/#pair=<code>` link in the
browser. The fragment is not sent in the URL request. The page exchanges it once and removes it
from the address bar. Codes expire in five minutes; sessions expire in 30 days. Only hashes are
stored in the sibling `browser.db`.

| Endpoint | Behavior |
| --- | --- |
| `POST /v1/pair/exchange` | Public; JSON `{code: string}`. Returns `204` with `Set-Cookie: assistant_session=<secret>; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000`. |
| `GET /v1/session` | Returns `{via: "bearer"}` or `{via: "cookie", expires_at: number}`. |
| `POST /v1/logout` | Returns `204`. Revokes the cookie session and clears it with `Max-Age=0`; bearer logout is a no-op. |

Pairing exchange and authenticated responses use `Cache-Control: no-store`. If exchange has an
`Origin` header, it must equal `http://<Host>` or `https://<Host>` using the request's `Host` header.
Cookie authentication additionally requires `X-Assistant-Request: 1` for every method other than
`GET` and `HEAD`, with the same Origin rule. Valid bearer credentials take precedence and do not
require these CSRF checks. Run `assistant --home <dir> pair --revoke-all` to remove every browser
session and pending pairing code.

The listener defaults to `127.0.0.1:8711`. To use it from a phone, bind only to the server's
Tailscale address with `--listen <tailscale-ip>:8711` and pass that base URL to `pair --url`.
Never bind to `0.0.0.0` on an untrusted network. There is no in-process TLS: Tailscale (WireGuard)
encrypts the path, and the cookie is not `Secure`. A TLS-terminating proxy must preserve
`Host` and `Origin`. Cookies are not port-scoped, so other apps on the same host name can receive
the cookie. Do not serve untrusted apps on that host name.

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
| `GET /v1/channels/telegram` | `{enabled, health, routes, history}`: configured topic IDs and persona IDs, Telegram health, and up to 100 most recently inserted delivery intents |
| `GET /v1/decisions` | `{decisions: Decision[]}` across all statuses |
| `GET /v1/suggestions` | `{suggestions: Suggestion[]}` across all statuses |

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

`GET /v1/events` returns `text/event-stream` with either authentication method. Same-origin browser
`EventSource` uses the session cookie automatically. Each frame carries the durable sequence in `id`, the change kind in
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
`undo.created`, and `source.changed`. The Telegram worker reconciles fired reminders into its
outbox for the item's mapped persona topic; an overdue reminder is labelled late. A stable
reminder key prevents duplicate intents after restart. An uncertain Telegram send remains
ambiguous and is not retried automatically; firing is not proof of delivery.
Telegram health includes `status`, `last_poll_at`, `retry_at`, `failed_deliveries`,
`ambiguous_sends` and `repair_needed`. Telegram health times are Unix **seconds**, and zero
`retry_at` means no scheduled retry; null means no state was recorded. Poll status, gap, and
retry are global to the database and cannot be attributed to the currently configured owner or
group (`poll_scope: "unattributed"`). Delivery counts and history are scoped to the configured
owner and group; without that configuration counts are null and history empty. Delivery repair
targets are included only when linked to a delivery of that owner and group. Unmapped personas
are computed afresh from pending decisions and fired reminders for open items; route changes are
computed from those same records and the current owner/group's queued, unsent intent. The reads
share a read-only SQLite snapshot. Historical repair rows without owner attribution are omitted
(`unattributed_repairs_omitted: true`); consult local CLI health for a complete historical list.
No chat IDs are returned. Routes reflect in-memory
configuration, including the coordinator's General topic, not delivery history.

History lists **recorded delivery intents**, not confirmed sends, using the recorded topic and
current canonical decision status and answer surface when available. `done_outcome` is `sent`
when a `done` intent has a recorded Telegram message ID, otherwise `retired`; other states carry
null. `recorded_at` is null because delivery times are not recorded; insertion order is not proof
of send time. Persona comes from the canonical decision or reminder's item, or the coordinator
for digest intents; other notifications have unknown persona. No message text, message IDs,
callback tokens, credentials or raw mail are exposed. Conversations are not available through
this API.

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

Domain errors are JSON `{error: code}`: `401 unauthorized`, `403 forbidden` (CSRF/Origin check),
`403 invalid_code` (unknown, used or expired code), `400 invalid`, `404 not_found`,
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

The periodic pass connects admitted mail to authorized invoice workflows and resumes their
continuations. Existing workflow reads return stored records only. There are no HTTP routes here
for drafting, testing, granting, or activating definitions. Authenticated answers to
workflow-owned decisions resolve their local effects; observe the resulting events or re-read the
work item. The draft inspector's structural check is not a scenario replay or an authorization grant.
