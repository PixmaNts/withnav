# Assistant HTTP API

`assistant serve` runs the engine host: it owns `data/engine.db` (tasks, cards, workflows, runs)
and serves the web app and the owner's API under `/api/v1/`. Browser credentials live apart in
`data/browser.db`. The proof-of-concept `/v1/` API on `work.db`, documented after this section,
is only served by the hidden `legacy-serve` command until the engine replaces it.

## Engine host (`/api/v1/`)

Every route has one class; any other method or path answers `404 not_found`, never the page.
`HEAD` is not declared on any route, so it gets that `404` too (with no body, as HEAD requires).

| Method and path | Class | Answer |
| --- | --- | --- |
| `GET /`, `GET /assets/*` | Public | the web app; strict Content-Security-Policy (inline scripts allowed by SHA-256 only), `Referrer-Policy: no-referrer` |
| `GET /api/v1/health` | Public | `{"status": "ok"}`, liveness only |
| `POST /api/v1/pair/exchange` | Public | body `{"code": "..."}`; `204` with the session cookie, `401 unauthenticated` for an unknown, used or expired code |
| `GET /api/v1/session` | Read | `{"via": "cookie", "expires_at": "<RFC 3339>"}` or `{"via": "bearer"}` |
| `POST /api/v1/logout` | Owner | `204`, revokes the session and clears the cookie (`Max-Age=0`) |
| `GET /api/v1/tasks?state=&assignee=&category=&cursor=&limit=` | Read | a page of tasks |
| `GET /api/v1/tasks/{id}` | Read | one task with `ETag: "<revision>"` |
| `GET /api/v1/cards?state=&cursor=&limit=` | Read | a page of cards |
| `GET /api/v1/cards/{id}` | Read | one card |

- **Public**: no credential; at most 120 requests per minute per client address
  (`429 rate_limited` with `Retry-After`).
- **Read**: the paired browser cookie or `Authorization: Bearer $ASSISTANT_TOKEN`; `GET` only.
- **Owner**: the paired browser cookie only; a bearer gets `403 owner_only`. Every non-`GET`
  also needs `X-Assistant-Request: 1` (else `403 csrf`) and exactly one `Origin` equal to the
  allowed origin (else `403 origin`, a missing `Origin` included).

The allowed origin is `--public-origin` when set, else `http://<listen address>` plus
`http://localhost:<port>` on a loopback address. A foreign `Origin` on the pairing exchange is
refused too; a script without `Origin` may exchange a code. The cookie is
`assistant_session=<secret>; Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000`, plus `Secure`
when the public origin is `https://` (behind a trusted HTTPS proxy).

**Pairing.** Only the local command line mints a code: `assistant --home <dir> pair --url
<base url>` prints `<base url>/#pair=<code>` (single use, five minutes). The page reads the
fragment, removes it from the address bar and exchanges it. No route mints a code.

**Lists.** Newest first on the creation order, `limit` 1 to 200 (default 50); pass the page's
`next_cursor` as `cursor` for the next, older page (absent on the last page). Every page carries
`watermark`, the highest change-log sequence of the snapshot it was read from. Filters are
equality: task `state` (`todo`, `running`, `waiting`, `blocked`, `done`, `failure`, `cancelled`),
`assignee` (`owner`, `unassigned`, `persona:<id>`), `category`; card `state` (`pending`,
`approved`, `refused`, `expired`, `withdrawn`). Times are RFC 3339 in UTC; ids are opaque.

```json
{"items": [{"id": "demo-task-edf", "title": "Payer la facture EDF de décembre (82,00 €)",
  "description": "...", "kind": "task", "category": "factures", "state": "todo",
  "assignee": {"kind": "owner"}, "creator": {"kind": "workflow", "id": "budget"},
  "due_at": "2026-12-12T09:00:00Z", "source_label": "démo", "provenance": "workflow",
  "revision": 0}], "next_cursor": "1", "watermark": 0}
```

A card item: `id`, `state`, `subject` (`{"kind": "change", "change_id"}` or `{"kind": "step",
"run_id", "node_id", "iteration"}`), `request` (exactly what it shows), `options`, `urgent`,
`binding`, `created_at`, `expires_at`, and once answered `answered_at`, `answer`, `surface`.

**Errors** are RFC 9457 problems, `Content-Type: application/problem+json`:
`{"status": 401, "title": "Unauthorized", "code": "unauthenticated"}`. Codes: `400 malformed`
(bad JSON, an unknown body field or query parameter, a body over 2 MiB), `401 unauthenticated`, `403 owner_only`,
`403 csrf`, `403 origin`, `404 not_found` (also for an id that is not UTF-8), `422 invalid` (with `errors: [{code, path,
message}]`), `429 rate_limited`, `500 internal`. Every `/api/` answer is `Cache-Control: no-store`.

## Proof-of-concept API (`legacy-serve`, `/v1/`)

The proof of concept owns `data/work.db`; this API is independent of the WithNav chat API. Except for
pairing exchange, `/v1/*` routes require a valid browser session or `Authorization: Bearer <token>`.
`ASSISTANT_TOKEN` must still be set to at least 32 visible ASCII characters before `serve`. Generate
it with a cryptographic random source; never put it in a URL or give it to the browser. Static
assets are public but contain no data.

Host setup for the local chat and Instinct models, Thunderbird MCP, Telegram bot and topics,
listener, and browser pairing is in the [assistant README](README.md).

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
| `GET /v1/workflows/{id}` | `{workflow: Workflow, versions: WorkflowVersion[], runs: WorkflowRun[], studio: {trigger, allowed: string[], never: string[], steps, has_graph} \| null}`; `allowed` is the current grant intersected with the persona mandate |
| `GET /v1/team` | `{personas: Persona[], items: WorkItem[], workflows: Workflow[]}` |
| `GET /v1/sources` | `{sources: SourceHealth[]}` |
| `GET /v1/channels/telegram` | `{enabled, health, routes, history}`: configured topic IDs and persona IDs, Telegram health, and up to 100 most recently inserted delivery intents |
| `GET /v1/decisions?window=all\|recent` | `{decisions: Decision[]}`; default `all` |
| `GET /v1/suggestions?window=all\|recent` | `{suggestions: Suggestion[]}`; default `all` |

`today.health` includes both healthy and unchecked sources: distinguish them by `status`, never
interpret `unchecked` as an empty source. Today’s `activities` includes routine entries; clients
may hide them using `routine`. `done_recently` contains up to four items.

`window=recent` includes pending decisions and decisions closed in the last seven days, and
unexpired active suggestions plus suggestions closed in the last three days. These are rolling
24-hour days in server time, with inclusive cutoffs. An active suggestion past its deadline
counts against the three-day window at `expires_at`, even if the periodic pass has not yet
recorded its transition to `expired`. Reads do not advance state or emit events. `window=all`
and work item details retain the full history, including closed records with no known close time.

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

An authenticated `paid` message in Budget's Telegram topic or web Ask records the owner's
statement for the sole open tracked Budget bill, using the same completion command and reminder
cancellation as the web. Multiple open tracked bills create one Budget decision; its answer
selects the bill. The shortcut accepts only the exact word `paid` and never executes a payment.
The payment reply currently does not expose the completion undo token.

## Ask and persona conversations

Each conversational persona (`coordinator`, `budget`, `ops`, `shopper`) has one conversation. The
web app's Ask and Telegram's General topic share the Coordinator's; a Telegram topic shares its
mapped persona's.

| Endpoint | Body | Response |
| --- | --- | --- |
| `GET /v1/ask` | none | `{thread: "coordinator", messages: Message[], awaiting: string[]}` |
| `POST /v1/ask` | `{text: string, client_id?: string}` | `202` with the `GET` shape plus `message: Message`, the owner message |
| `GET /v1/threads/{persona}` | none | The same shape for any conversational persona; `404 not_found` otherwise |

`text` is trimmed, must be nonempty and at most 8000 characters (`400 invalid`). `client_id`
(1–64 ASCII letters, digits, `-` or `_`) makes a retried POST idempotent: the same id returns
the message first admitted and queues nothing new. Without it every POST is a new message.

`POST` only queues the message; the answer arrives later as a `message.created` event (re-read
`GET /v1/ask`). `awaiting` lists the owner message IDs still waiting for an answer. A persona
whose model fails three times answers with a notice (`failed: true`) instead. No persona has a
tool that acts (the Coordinator may only load its workflow-authoring instructions): when a
request needs an action it may not take, its answer carries `decision_id`, the
ID of one pending `approval` decision (options `Approve`, `Not now`) attached to a new open
`request` item whose next actor is the owner. Answering it records the answer only; nothing is
performed.

When a persona's turn stops on a tool call that needs the owner's permission, its message gets
a notice (`author: "persona"`, `decision_id` set) instead of an answer, and one pending
`approval` decision with options `Allow once` and `Deny`, attached to an open `permission`
item, shown with the other decisions and in the persona's Telegram topic. Answer it with
`POST /v1/decisions/{id}/answer`. `Allow once` runs that one call in the same conversation and
the persona's answer follows; `Deny` refuses it and the persona answers without it. Either way
the item closes. Until then the owner message stays in `awaiting` and that persona's later
messages wait, even those already due in the same pass.

A restart (or a turn whose end is not seen) never reruns a turn that may have called a tool with
effects; the message is answered with a `failed: true` notice instead:

| When the process stopped | The decision | The notice says |
| --- | --- | --- |
| Question unanswered | withdrawn, with `withdrawn_reason` | the call was not run |
| A one-pass run (`assistant tick`) ended | withdrawn, with `withdrawn_reason` | the call was not run; questions wait only under `serve` |
| Answered, not yet passed to the persona | stays answered | the call was not run |
| Answered and being passed to the persona | stays answered | whether the call ran is unknown |
| A turn of a persona with an effectful tool in flight | none | whether a tool ran is unknown |

A turn of a persona without such a tool is asked again, and one that never reached the persona
is retried. Each notice names the tools the turn is known to have used.

```text
Message {id, thread, author: "owner" | "persona", persona_id, via: "web" | "telegram", text, reply_to?, decision_id?, failed: boolean, at}
```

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
`undo.created`, `source.changed`, and `message.created`. The Telegram worker reconciles fired
reminders into its outbox for the item's mapped persona topic; an overdue reminder is labelled
late. A stable reminder key prevents duplicate intents after restart. An uncertain Telegram send
remains ambiguous and is not retried automatically; firing is not proof of delivery.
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
callback tokens, credentials or raw mail are exposed. Persona conversations are available through the thread endpoints.

## JSON types

```text
Persona {id, name, role, topic, may: string[], asks_first: string[]}
WorkItem {id, title, kind?, status, persona_id, next_actor, waiting_for, why, due_at?, facts: JSON, workflow_id?, created_at}
Evidence {id, item_id, kind, label, reference, at}
Handoff {id, item_id, actor, description, at}
Decision {id, item_id, persona_id, kind, title, context, evidence_refs: string[], options: string[], status, answer?, answered_via?, answered_at?, withdrawn_reason?, withdrawn_at?, closed_at?, created_at}
Suggestion {id, item_id, title, context, expires_at, status, closed_at?, created_at}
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

A decision's `closed_at` is its `answered_at` or `withdrawn_at`. A hidden suggestion closes when
hidden; an expired suggestion closes at `expires_at`, which can precede the `suggestion.expired`
event's `at` if the periodic pass ran late. Open records have `closed_at: null`. For older
records, reads recover missing timestamps from the answer, deadline, or durable transition
event as appropriate. If no timestamp is known, it stays null; it is not replaced by creation
time. Historical event payloads are replayed unchanged and may lack the new fields.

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

## Invoice workflow authoring

These routes use the same owner authentication and browser CSRF checks as the rest of `/v1`.
`WorkflowEdit`, `EditSuggestions` and `DecisionGraph` use the shapes in `web/src/api/types.ts`.

`GET /v1/workflows/invoice-setup` returns the fixed setup proposal, its separate version
permissions and Budget standing mandate, and the mail scope. To activate it, the authenticated
owner sends `POST /v1/workflows/invoice-setup` with exactly the returned `proposal`,
`version_permissions` and `standing_mandate`. Both grants are recorded atomically with version 1
and its active pointer. The workflow may process previously admitted mail as well as future mail.
Setup refuses an existing invoice workflow or Budget mandate rather than silently overwriting it.

| Endpoint | Body | Result |
| --- | --- | --- |
| `GET /v1/workflows/{id}/edit` | — | Latest visible `WorkflowEdit`, or `null` |
| `GET /v1/workflows/{id}/edit-suggestions` | — | `EditSuggestions`; empty for unsupported workflows |
| `GET /v1/workflows/{id}/graph` | — | Fixed invoice `DecisionGraph` with recorded observation samples, or `null` |
| `POST /v1/workflows/{id}/edit` | `{request: string}` | `WorkflowEdit` in `clarify`; unsupported requests offer no choice and create no executable draft |
| `POST /v1/workflow-edits/{id}/clarify` | `{option_id: "new-invoices"}` | Immutable review with TOML diff, permission delta and sandbox results |
| `POST /v1/workflow-edits/{id}/activate` | `{grant: boolean}` | `WorkflowEdit` in `active`; requires `grant: true` when the displayed delta is nonempty |
| `POST /v1/workflow-edits/{id}/revert` | empty | `WorkflowEdit` in `reverted`; restores the previous version for new admissions |
| `POST /v1/workflow-edits/{id}/discard` | empty | `204`; closes the edit without reverting or changing the active definition |

Only an already selected, active `invoice-tracking` schema 1 version can be edited. Browser
requests follow a bounded grammar: suggestion IDs `remind-before-N`, `Remind me N days before the
due date` or `Remind me N days earlier` (singular `day` for 1; proposed lead 0–60 days).
This does not modify existing reminders, pinned runs or the standing mandate. An unsupported
step (including touching mail or executing a payment) is refused. Legacy records are not converted.

The server stores the draft, diff and test results in `work.db` before activation. Replays run the
invoice engine in disposable in-memory SQLite with scripted extraction and sandbox-only authority.
Up to five runtime-owned invoice runs use the original item-created facts, comparing old and new
timing; no historical input means fixture checks only. This is not replay of raw mail, model calls
or production authority. Graph samples represent real stored routing outcomes, not proof of replay.

Activation rechecks the base version, reviewed permission delta and results, then atomically writes
the new immutable version, an exact owner-attributed version grant, and the active pointer. A base
version without an exact prior grant contributes no authorized permissions to the comparison.
Activation cannot grant a persona mandate. Revert preserves history and the grants of pinned runs;
it does not unwind effects already performed. Closed or superseded review IDs cannot activate.
SSE additionally emits `workflow_edit.created`, `.reviewed`, `.activated`, `.reverted`, `.closed`,
`workflow.reverted` and `workflow_version_grant.created`.

The periodic pass connects admitted mail to authorized invoice workflows and resumes their continuations.
