# Technical specification 10: surfaces

Status: **in service in another form**. Written 2026-12-08 as a design; checked against the code of
release 0.11.0 on 2026-12-22. The contract of the web API is
[`crates/assistant/API.md`](../../../crates/assistant/API.md); the behaviour of Telegram and of the
settings is in the [README](../../../crates/assistant/README.md). Section 3.3 (credentials) and section
5.3 (quiet hours) are close to the code. Product specification:
[assistant-engine.md](../assistant-engine.md) (sections 2.3, 3.4, 3.6, 5.3, 6.3, 7.5, 10; stories 6,
7, 8, 10, 15). Wire rules: [zoom 7](07-inputs-and-apis.md) section 6. Owner identity, cookies and
exposure: [zoom 6](06-rights-guard-secrets.md) sections 4 and 5. Code placement:
[zoom 9](09-software-architecture.md).

Scope: the contracts of the three places where the owner meets the engine: the **web app API**, the
**Telegram gateway** and the **settings**. Screens, layout and frontend code are out of scope: this
document says what the server guarantees, whatever the screens look like.

Labels used below: **(default)** is a routine technical choice made here, revisable without the
owner; **(assumption)** is something this chapter relies on and another chapter must confirm;
**(pending)** depends on an owner decision not taken yet.

| Decided by the owner (2026-12-08) | Pending |
| --- | --- |
| **Quiet hours**: nothing is held. Non-urgent messages and cards go out at once **without sound**; a non-urgent card created during quiet hours expires one hour after quiet hours end; urgent cards notify normally (section 5.3) | Revoke button without a card (rights chapter) |
| **Rejected mail**, first version: review and dismiss only; releasing a mail into the workflows is out of scope (section 3.6) | |
| **Secret entry** requires a paired browser (section 6) | |
| **Pairing codes** are minted only by the local command line, never over HTTP (section 3.3) | |

**Since then:** a right is withdrawn on the page without a card (2026-12-22); rejected mail was removed with
the mail reader (2026-12-22); a paired browser can mint a pairing link
([ADR 0039](../../adr/0039-paired-browser-adds-devices.md)). Provider keys are not in the vault: they are in
`config/auth.json` ([ADR 0033](../../adr/0033-encrypted-secrets-vault.md)).

## 1. One engine, two surfaces

Both surfaces are thin: they authenticate the owner, turn his gestures into engine commands and
render engine state. Neither holds state of its own beyond delivery bookkeeping (Telegram update
offset and outbox, browser sessions). A card or a task exists once in `engine.db`; a conversation
message exists once in the harness's conversation store (section 2); each surface shows it.

```mermaid
flowchart LR
    owner(("Owner"))
    cli["assistant pair<br/>(local command line)"]
    subgraph TG["Telegram gateway"]
        poll["Poller<br/>(one getUpdates)"]
        out["Outbox sender<br/>(pacing, silent at night)"]
    end
    subgraph WEB["Web app API"]
        http["HTTP + JSON<br/>/api/v1"]
        sse["SSE stream<br/>(committed changes)"]
    end
    subgraph ENGINE["Engine"]
        conv["Conversations<br/>(harness store)"]
        cards[("Cards")]
        kanban[("Kanban")]
        settings[("Settings")]
        log[("Change log<br/>(type, id, sequence)")]
    end
    owner <--> TG
    owner <--> WEB
    cli -- "pairing code" --> WEB
    poll -- "owner message, card answer" --> conv
    poll --> cards
    http --> conv
    http --> cards
    http --> kanban
    http --> settings
    conv -- "reply, notice" --> out
    cards --> out
    ENGINE --> log --> sse
```

## 2. Conversations

**As built.** Each Telegram place has its own conversation, separate from the page's, and also listed there.
The page has full conversations with every persona. A message sent on Telegram while a turn runs is not
queued: the chat says so. The design of 2026-12-08 follows.

- **One coordinator conversation** is shared by the web app and Telegram General **(default)**: a
  message from either surface becomes the next turn of the same harness session, labeled with its
  surface. The reply goes to the surface of the message that triggered the turn; the web thread
  shows every message from both surfaces. Example: the owner writes in General at 12:00; the reply
  appears in General and in the web thread, but is not sent again to General when he later writes
  from the web.
- A message that arrives while a turn runs is queued as the next turn (the harness bus's next-turn
  delivery, already used by persona hosts).
- **Who owns the transcript.** The owner-visible coordinator and persona conversations live in the
  harness's conversation store, one store per persona (zoom 2 section 1, zoom 9), not in
  `engine.db`. The web API reads them through the harness session service. Because that store is
  another SQLite file, a new message cannot share a transaction with the engine's change log; the
  stream therefore announces conversations by position (section 3.5): `conversation.changed` names
  the conversation and the harness's latest message sequence, and the client fetches the messages
  after the last one it holds. At startup the engine appends one `conversation.changed` per
  conversation, so a notification lost in a crash is repaired by the next client read.
- **A reply cut by a crash.** Partial reply text reaches the web only as ephemeral stream events
  (`conversation.delta`, no id, never replayed). The harness writes the reply message when the turn
  ends **(assumption, zoom 9: confirm that a cut turn leaves no partial assistant message)**. After a
  restart the turn is not resumed, because its tool calls may already have had effects (zoom 4
  section 4): the engine adds a fixed notice "The assistant restarted before answering; send your
  message again if still needed" on the surface of the unanswered message.
- **Persona topics** are on Telegram. The web app shows each persona's conversation **read-only**
  (`GET /personas/{id}/conversation`), so a message that could not be delivered to a dead topic
  (section 5.4) stays readable.
- **A paused persona does not call a model.** A message in its topic gets one fixed reply, without
  any model call: "Budget is paused (daily budget reached). Resume it in the web app." Its linked
  workflows stay held (zoom 4 section 5.4). Only the coordinator's conversation with the owner has
  no budget limit (zoom 4 section 5.3).

## 3. Web app API

**As built.** The reference is the [HTTP API](../../../crates/assistant/API.md). In service from this section:
the base path, RFC 9457 errors, `If-Match` on tasks, the credentials and route classes of 3.3. **Not
built:** `Idempotency-Key`, watermarks, the change stream (3.5), cost fields, simulations with an
estimate, workflow drafts. Settings have no single route: each screen has its own.

### 3.1 Conventions

| Topic | Rule and example |
| --- | --- |
| Base path | `/api/v1/` (zoom 7). The proof-of-concept routes under `/v1/` are replaced, not kept beside it. |
| Requests | JSON; unknown fields and duplicate keys are refused (same rule as the input API). `{"title": "Pay EDF", "colour": "red"}` on task creation is `400` because `colour` is unknown. |
| Responses | JSON; clients ignore unknown fields, so adding a field is not a new API version. |
| Types | TypeScript types generated from the Rust request, response and stream types, checked in CI (zoom 7). |
| Ids | opaque strings; the client never parses them. |
| Time | RFC 3339 in UTC on the wire (`2026-12-08T07:00:00Z`); the client renders in the configured time zone, read from settings. |
| Money | integer minor units plus ISO 4217 currency: `{"amount": 8200, "currency": "EUR"}` is €82.00. |
| Model cost | integer **micro-units** of the currency, because a model call often costs less than a cent: `{"cost_micros": 750, "currency": "EUR"}` is €0.00075. Budgets use the same unit. |
| Lists | keyset pagination, newest first, on an order that never changes after creation (creation sequence, then id): `?cursor=&limit=`, default 50, maximum 200. Every page carries its own `watermark` (section 3.5). |
| Revisions | a resource that can be edited carries an integer `revision`, returned as `ETag: "7"`. A mutation sends `If-Match: "7"`. Missing header: `428 revision_required`; another revision: `412 stale_revision` with the current representation. |
| Retries | creating mutations (send a message, create a task, start a simulation) take an `Idempotency-Key` header. The same key and body within 24 hours returns the first response and creates nothing; the same key with another body is `422 idempotency_mismatch`. |
| Untrusted text | the server never returns HTML. A field holding Markdown says so (`"format": "markdown"`). Every text derived from outside data carries `provenance` (`owner`, `persona`, `workflow`, `external`), so a screen can show a mail-derived title as an observation, never as an instruction (zoom 4 section 1). |
| Secrets | never returned: a secret appears as name, scope, expiry and `set` / `unset`. |

### 3.2 Errors

Errors use RFC 9457 problem details (`application/problem+json`: a JSON body with `status`, `title`
and a stable machine-readable `code`) **(default)**. Validation errors list `{code, path, step_id,
message}` items, the diagnostics shape of zoom 3 section 3.

| Status | `code` | When |
| --- | --- | --- |
| 400 | `malformed` | bad JSON, unknown field |
| 401 | `unauthenticated` | no credential, or an expired browser session |
| 403 | `owner_only` | a bearer token on an owner route (section 3.3) |
| 403 | `csrf`, `origin` | a browser mutation without the CSRF header, or without an `Origin` equal to the allowed origin |
| 404 | `not_found` | unknown resource, and every unclassified route |
| 409 | `card_not_pending`, `card_changed`, `card_withdrawn`, `stale_base`, `transition_refused`, `estimate_changed` | the state moved under the request (sections 3.4, 4.2) |
| 410 | `gone` | a consumed secret entry link |
| 412 / 428 | `stale_revision` / `revision_required` | `If-Match` mismatch / absent |
| 422 | `invalid`, `idempotency_mismatch` | validation failed (with items); idempotency key reused with another body |
| 503 | `writer_unavailable`, `disk_floor` | with `Retry-After` (zoom 2 section 7) |

### 3.3 Credentials

Three credentials reach the web listener:

- **Paired browser session**: a cookie obtained by exchanging a pairing code (below). It stands for
  the owner in front of his browser.
- **Bearer token**: the service's machine credential (`Authorization: Bearer ...`), used by local
  scripts and health probes. It **can only read**.
- **Source credentials** of the input API (zoom 7 section 3): they reach only `POST /api/v1/events`
  and the provider webhook routes, which belong to zoom 7 and are not part of this chapter's routes.

**Pairing.** Since 0.11.0 a browser already paired can also mint a link, list the paired browsers and
sign one out ([ADR 0039](../../adr/0039-paired-browser-adds-devices.md)); the rest of this paragraph
is the first design. A pairing code is minted only by the local command line, `assistant pair --url <url>`,
which writes the hashed code straight into `browser.db` and prints the link to open, as today. There
is **no HTTP route that mints a code**, so neither the bearer token nor a remote caller can obtain a
browser session. The page trades the code once at `POST /api/v1/pair/exchange` (public, single-use,
5 minutes) for the session cookie (30 days, `HttpOnly`, `SameSite=Strict`, `Secure` behind a trusted
HTTPS proxy, zoom 6 section 5). Example: on the host, `assistant pair --url https://assistant.example`
prints `https://assistant.example/#pair=...`; opening it on the phone pairs the phone.

**Route classes.** Every route belongs to exactly one class; the class is part of the route table
in code, and a route without a class is not mounted (it answers `404`). A test enumerates the
mounted routes and fails on any route missing from the table of section 3.4.

| Class | Credential accepted | Extra checks |
| --- | --- | --- |
| **Public** | none | rate-limited |
| **Read** | paired browser session or bearer token | `GET` only |
| **Owner** | paired browser session only; a bearer token gets `403 owner_only` | on every non-`GET`: header `X-Assistant-Request: 1` (the CSRF header) and an `Origin` header equal to the allowed origin; a mutation without `Origin` is refused |

There is no separate consent class: every gesture that changes state, from moving a task to
approving a card, needs the owner in front of a paired browser. The **allowed origin** is the
configured public origin (zoom 6 section 5); when none is configured it is derived from the listen
address and port (`http://127.0.0.1:8711`, plus `http://localhost:8711` for a loopback address).
This replaces today's check, which accepts a request without `Origin`.

### 3.4 Routes

All paths below are under `/api/v1/` except the web app files and the secret entry page. One group
per screen of product section 10.2.

| Screen | Method and path | Class | Contract |
| --- | --- | --- | --- |
| Web app files | `GET /`, `GET /assets/*` | Public | the embedded single-page app; strict Content-Security-Policy, `no-referrer` |
| Health | `GET /health` | Public | liveness only, no state |
| Pairing | `POST /pair/exchange` | Public | code → session cookie (section 3.3) |
| Session | `GET /session` | Read | how the caller is authenticated, session expiry |
| | `POST /logout` | Owner | ends this browser session |
| Conversation | `GET /conversation?after=` | Read | coordinator messages after a harness sequence (section 2) |
| | `POST /conversation/messages` | Owner | `202` with the message id; the reply arrives through the stream |
| Kanban | `GET /tasks?state=&assignee=&category=`, `GET /tasks/{id}` | Read | |
| | `POST /tasks` | Owner | idempotency key |
| | `PATCH /tasks/{id}` | Owner | `If-Match`; state rules below |
| Cards | `GET /cards?state=`, `GET /cards/{id}` | Read | section 4 |
| | `POST /cards/{id}/answer` | Owner | section 4.2 |
| Workflows | `GET /workflows`, `GET /workflows/{id}`, `GET /workflows/{id}/versions/{v}`, `GET /workflows/{id}/diff?from=&to=` | Read | the graph is computed by the server from the nested blocks (zoom 3 section 2) |
| | `POST /workflows/{id}/drafts` | Owner | owner edit: `422` with diagnostics, or `201` with its change and its web-only card (zoom 3 section 5) |
| | `POST /workflows/{id}/disable`, `POST /workflows/{id}/enable` | Owner | disable waits for runs to end (product 4.7) |
| Simulations | `POST /workflows/{id}/simulations/estimate` | Owner | upper cost bound (zoom 3 section 7); spends nothing |
| | `POST /workflows/{id}/simulations` | Owner | carries `max_cost_micros` from the estimate; a bound recomputed higher at start is `409 estimate_changed` with the new estimate |
| | `GET /simulations/{id}` | Read | |
| Runs | `GET /runs?workflow=&state=`, `GET /runs/{id}` | Read | path, decisions, masked node results, effects with outcome; sensitive workflows show only what zoom 1 section 9 keeps |
| | `POST /runs/{id}/cancel` | Owner | between steps (zoom 1 section 8) |
| Personas | `GET /personas`, `GET /personas/{id}`, `GET /personas/{id}/memory`, `GET /personas/{id}/conversation` | Read | tools and budget are read from the definition; changing them is a definition draft with a card |
| | `PUT /personas/{id}/memory/{file}` | Owner | memory files are not part of the definition and need no card (zoom 3 section 4) |
| | `POST /personas/{id}/pause`, `POST /personas/{id}/resume` | Owner | |
| | `POST /personas/{id}/topic/create` | Owner | the owner's decision after a topic creation in doubt (section 5.5) |
| Rights | `GET /grants?holder=&target=` | Read | |
| | `POST /grants/{id}/revoke` | Owner | **(pending, zoom 6 decision 1)**: mounted only if the owner keeps the revoke button |
| Inputs | `GET /inputs`, `GET /inputs/{id}`, `GET /event-conflicts` | Read | health is *checked* or *couldn't check* with the last success, never a blank (product 3.3) |
| | `POST /inputs/{id}/check` | Owner | polls now; same rules as a scheduled poll |
| Rejected mail | `GET /rejections` | Read | section 3.6 |
| | `POST /rejections/{id}/dismiss` | Owner | section 3.6 |
| Secrets | `GET /secrets` | Read | names, scope, expiry, set / unset |
| | `GET /secret-entry/{token}` | Public | unpaired visitors get pairing instructions only; paired browser required to render the form; no token consumed |
| | `POST /secret-entry/{token}` | Owner | paired browser, CSRF and allowed Origin; neither route is under `/api/v1/` (section 6) |
| Extensions | `GET /extensions/{id}/proposal` | Read | declarations, diff, tests, authorizations ([zoom 8](08-n2-extensions.md)); approval is a web-only card |
| Settings | `GET /settings`, `GET /settings/audit` | Read | section 7 |
| | `PATCH /settings`, `POST /settings/telegram/test` | Owner | |
| Stream | `GET /stream` | Read | section 3.5 |

**Task states from the web.** Product section 6.1 lets the owner move a task "any → any", but zoom 4
makes the dispatcher the only actor that moves a task to *running*, because *running* means a
delivered session holding a lock. The API therefore accepts every target state except *running*:
to make a persona work on a task, the owner moves it to *to do* with wake reason `owner`, and the
dispatcher delivers it. `PATCH` with state *running* is `409 transition_refused`. Moving a running
task elsewhere (done, cancelled) bumps its lock generation, so the session working on it can no
longer write or start an effect (zoom 4 section 4).

### 3.5 Snapshots and the stream

**Planned, not built.** Only a conversation has a live stream
(`GET /api/v1/personas/{persona}/conversations/{id}/events`).

Definitions:

- **Change log**: an append-only table in `engine.db` written in the same transaction as the state
  it describes. Each row holds only **(type, entity id, sequence)**, never a copy of the content.
- **Sequence**: the change log's monotonically increasing number. A stream event id is
  `<stream identity>:<sequence>` (zoom 7 section 6).
- **Watermark**: the highest sequence visible in the read snapshot that produced a response.

Rules:

- **Rendering at publish.** The stream publishes rows in sequence order and renders each one at
  publish time from current state, as the same **list-item representation** that list endpoints
  return. There is no second store of content. Two changes of the same task (sequences 41 and 43)
  may therefore both publish the task at revision 9; the client keeps, per id, the highest
  `revision` it has seen.
- **Deletion.** An entity that no longer exists is published as `{"type": "task", "id": "...",
  "deleted": true}`.
- **Pages.** Each page is read in its own short read transaction (long readers block the WAL
  checkpoint, zoom 2 section 4) and carries the watermark of that transaction. The client opens the
  stream from the watermark of the **first** page it loaded. Any change after that first page is
  then either replayed by the stream or already contained in a later page; both are merged by
  revision. Example: page 1 is read at watermark 100, page 2 at watermark 104; the stream starts
  after 100 and replays 101 to 104, which the client merges without loss or double application.
- **Filtered lists.** Filters are equality on fields present in the list item (state, assignee,
  category, workflow). The client applies the same filter to every published item: an item that no
  longer matches is removed from the list (a task moved from *waiting* to *done* leaves the
  "waiting" view); a new matching item newer than the loaded range is inserted at the top; one
  older than the loaded range is left for the page that will contain it.
- **Resync.** A cursor that is expired, unknown, ahead of the stream or from a replaced stream gets
  a `resync_required` event without id, then the stream closes; the client drops its state, reloads
  its first page and reconnects from the new watermark (zoom 7). The change log is kept at least
  24 hours **(assumption, zoom 2 decides)**; a client further behind resyncs.

Change types: `task`, `card`, `run`, `workflow`, `simulation`, `persona`, `source_health`,
`rejection`, `settings`, and `conversation` (position only, section 2). Ephemeral events without id,
never replayed: `conversation.delta` (partial reply text), `conversation.activity` (tool progress),
heartbeat.

```mermaid
sequenceDiagram
    participant C as Client
    participant A as Web API
    participant L as Change log

    C->>A: GET /tasks?state=waiting
    A-->>C: page 1, watermark 100
    C->>A: GET /stream (after 100)
    A->>L: rows after 100
    L-->>A: (task, edf, 101), (task, edf, 103)
    A-->>C: id 101: task edf rendered now (revision 9, state done)
    A-->>C: id 103: task edf rendered now (revision 9)
    Note over C: keep revision 9 once, edf no longer matches "waiting" so it is removed
    C->>A: GET /tasks?state=waiting&cursor=...
    A-->>C: page 2, watermark 104 (merged by revision)
    A-->>C: resync_required (no id), when the cursor is too old
```

### 3.6 Rejected mail

**Abandoned**, 2026-12-22, with the mail reader: no such route exists.

A **rejected mail** is a mail the injection filter set aside, or one the connector found definitively
unreadable (zoom 7 section 5). Both are listed by `GET /rejections`, each with: its disposition
(`rejected` or `unreadable`), the mail reference (account, folder, message key), the sanitized
reason, and a short preview of header fields taken from the listing: sender address, date and
subject cut to 120 characters, marked `provenance: external`. No body or attachment is ever stored
or shown (zoom 7). The preview is shown to the owner only, never given to a model.

The owner can **dismiss** a rejected mail: its review state becomes `dismissed` and it leaves the
default list. That is all the first version does: there is no release into the workflows. Dismissing,
reloading the list or the connector seeing the same mail again on its next poll (it reuses the
committed disposition) create **no event and no run**. A false positive is handled by the owner in
his mail client.

## 4. Cards on both surfaces

**As built.** The binding, the single answer and the check of the base are in service. Telegram receives only
the questions of `ask` steps, in the private chat, or in General without one. Workflow and source cards
are answered on the page; approving them from Telegram is planned. After an answer the buttons go
away; the message is not rewritten with the final state.

### 4.1 One card, one binding, two renderings

A card (zoom 2, `card` table) is rendered from one representation: title, context blocks with
provenance, the request, up to 4 options, `urgent`, `expires_at`, state, and the answer with its
surface. For a structural change it adds the diff summary, the rights delta and the affected readers.

Every card carries a **binding digest**: the SHA-256 of the RFC 8785 canonical JSON of exactly what
the card asks the owner to approve.

| Card kind | Binding covers | Telegram | Web |
| --- | --- | --- | --- |
| Structural change asked through the coordinator | target, base version hash, proposed version hash, rights delta | General | yes |
| `ask` step of a run | run, step id, loop iteration, the context shown, the options | the linked persona's topic, General if it has none | yes |
| Run-time N2 escalation (zoom 8) | card showing the exact secret-free operation | same operation, bound to its digest and invocation | yes, for that exact operation only |
| Owner edit activation (zoom 3 section 5) | as a structural change | **never** | only |
| N2 extension creation or update (product 8) | as a structural change, with the bundle hash | **never** | only |

The API returns the full digest (64 hex digits) as `binding`; screens show its first 8 digits as
`binding_short`, so the owner can see that Telegram and the web show the same change. Web-only
cards are never sent to Telegram and get no button tokens, so no Telegram callback can name them.

On Telegram, a card that does not fit one message (section 5.2) shows the summary, the rights delta,
the short digest and a URL button to the web card; approval from Telegram stays possible (zoom 3
section 6). Outside text inside a card is quoted and introduced by its source ("From mail:").

### 4.2 Answering

The web sends `POST /cards/{id}/answer` with `{"option": "approve", "binding": "<64 hex>"}`;
Telegram sends the button's token, which is bound to one card and so to its binding. Both go through
the same transaction:

1. the answering credential is the owner's (zoom 6 section 4);
2. the card is pending, and its binding is the one submitted;
3. `expires_at` is still ahead **when the answer is processed**;
4. for a structural change, the approval runs **in the same transaction** the stale-base check and
   rights-delta recomputation of zoom 3 section 5: if the active version moved since the proposal,
   nothing is applied, the card ends withdrawn, and the coordinator is told to propose again.

| Outcome | Web | Telegram |
| --- | --- | --- |
| accepted | `200` with the card | callback toast "Approved", message edited |
| already answered | `409 card_not_pending` with the answer and its surface | toast "Already answered on the web" |
| binding differs | `409 card_changed` | cannot happen: a changed draft withdraws the card |
| withdrawn, replaced | `409 card_withdrawn` with `replaced_by`, the id of the new card | toast "Replaced by a newer request" |
| expired | `409 card_not_pending` (state expired) | toast "Expired" |
| stale base | `409 stale_base` | toast "Out of date; a new request will follow" |

```mermaid
sequenceDiagram
    participant E as Engine
    participant TG as Telegram gateway
    participant B as Browser (paired)
    actor O as Owner

    E->>E: card committed (pending, binding, expires_at)
    E->>TG: outbox: card message with option tokens
    E-->>B: stream: card (pending)
    alt answered on Telegram
        O->>TG: button press
        TG->>E: callback: owner, group, topic, message, token
        E->>E: one transaction: pending? before expiry? zoom 3 recheck, record answer
        TG->>O: answerCallbackQuery at once, then message edited: "Approved"
        E-->>B: stream: card (approved, telegram)
    else answered on the web
        O->>B: choose an option
        B->>E: POST answer {option, binding}
        E->>E: same transaction
        E->>TG: outbox: edit message, remove buttons
    end
    Note over E: a later answer on the other surface gets 409 or a toast
```

### 4.3 After the answer

The Telegram message is **edited**, never deleted, to show the final state and lose its buttons:

- answered: "Approved on the web at 09:12";
- expired: "Expired: counts as a refusal";
- withdrawn because the change was edited: "Replaced by a newer request", the new card following;
- withdrawn because its run was cancelled: "Withdrawn: the run was cancelled".

An edit is idempotent (Telegram's "message is not modified" counts as success); a failed edit (the
owner deleted the message, the topic is gone) never changes the card.

## 5. Telegram gateway

**As built.** One long poller in `assistant serve`, with its state in `data/telegram-state.json`: no table, no
outbox. A message is marked handled before it is handled, and an automatic message is sent at most once.
The private chat with the bot is a place like the forum's topics. Not built: photos and files, topic
creation, repair notices, retries through an outbox. The README describes the messages.

The current hand-written gateway on `reqwest` is kept (prior-art verdict, 2026-12-02): long polling
with the update offset advanced in the same transaction as the inbox row; an outbox with states
queued / sending / sent / ambiguous / failed and unique keys; card button tokens; repair targets.

### 5.1 Inbound

- One poller per bot (Telegram allows one pending `getUpdates` per bot). Subscribed update types:
  `message`, `callback_query` (button presses) and `my_chat_member` (the bot's own membership, to
  see it lose its admin rights) **(default)**. Edited messages are not subscribed, so they never
  arrive.
- Only the configured owner, a non-bot sender, in the configured group, is heard. Other senders and
  private chats with the bot are dropped, counted in health, never routed.
- Routing: General → coordinator; a topic bound to a persona → that persona (a paused persona
  answers with its fixed reply, section 2); an unbound topic → one fixed reply, no model call.
- Content **(assumption: first version)**: text, and photos passed to the session as images within
  the harness's attachment limits. Other media get a fixed reply ("not supported yet").
- **Button press acknowledgement** (`answerCallbackQuery`, which stops the spinner on the owner's
  button) is called directly right after the answer transaction, never through the outbox and never
  delayed.

```mermaid
flowchart TD
    upd["Update (getUpdates)"] --> tx["One transaction:<br/>inbox row + offset"]
    tx --> who{"Owner, non-bot,<br/>configured group?"}
    who -- no --> drop["Dropped, counted in health"]
    who -- yes --> cb{"Button press?"}
    cb -- yes --> card["Card answer transaction<br/>(section 4.2), then<br/>answerCallbackQuery at once"]
    cb -- no --> where{"Thread"}
    where -- "General" --> coord["Coordinator conversation<br/>(shared with the web)"]
    where -- "bound topic" --> paused{"Persona paused?"}
    paused -- yes --> pfixed["Fixed paused reply, no model"]
    paused -- no --> persona["Persona conversation"]
    where -- "unbound topic" --> fixed["Fixed reply, no model"]
```

### 5.2 Outbound

- **The outbox row is the effect record.** Enqueue records *queued* intent with the change that
  caused it (the card, the reply); no send is authorized yet. Immediately before the API call,
  the sender checks the live guard and performs commit 1 atomically with the transition to
  *sending*. Revocation while queued refuses the send; after that transition the send may finish.
  After restart a queued row still requires that check. A row left *sending* has unknown outcome
  and is recorded as *ambiguous*, never blindly resent.
- **Formatting** **(default)**: text is rendered from a small Markdown subset to Telegram HTML (bold,
  italic, code, preformatted, `https` links only); everything else is escaped, so a model writing
  `<script>` shows the characters. A `400 can't parse entities` is a definite failure before
  delivery, so the same row is retried once as plain text.
- **Long messages.** Telegram's limit is 4096 characters of text after entity parsing, counted in
  UTF-16 code units (an emoji often counts 2). A message is split at paragraph boundaries, then at
  line boundaries, then at sentence boundaries; a single block still too long is cut at a code point
  boundary outside any tag or entity. Each part is valid HTML on its own: tags open at the cut are
  closed at the end of the part and reopened at the start of the next (a preformatted block becomes
  two preformatted blocks). One outbox row per part (key: message key and part number), sent in
  order; a part that fails stops the following ones. The full text stays in the conversation store
  and is readable in the web app.
- **Link previews** are disabled on every message (zoom 6 section 6.4).
- **Pacing**: at most 20 messages per minute to the group **(default, Telegram's group limit)**;
  `429` waits for the `retry_after` it returns. Two lanes: edits of existing messages (card final
  states) go first and are never delayed behind new messages; new messages keep their order per
  topic, urgent cards first across topics.
- **Doubt**: a send that times out is *ambiguous* and is **never resent**; it creates one incident
  (zoom 1 section 6.2). Card answers stay safe: a card applies one accepted answer, whatever the
  number of messages.

```mermaid
stateDiagram-v2
    [*] --> Queued: intent, with the change that caused it
    Queued --> Sending: pacing allows, atomic guard + commit 1
    Queued --> Failed: guard refuses, no send
    Sending --> Sent
    Sending --> Failed: definite error
    Sending --> Ambiguous: timeout or interrupted send, never resent
    Failed --> Queued: definite formatting error only, plain-text retry once
    Sent --> [*]
    Failed --> [*]: dead target, repair notice (section 5.4)
    Ambiguous --> [*]: one incident
```

### 5.3 Quiet hours and the digest

**As built.** Quiet hours are in service as described. The digest is not a workflow: the host builds it from its
own data, without a model, once per local date.

**Quiet hours** (default 22:00–08:00 local, settings; start included, end excluded; computed in the
configured time zone across daylight-saving changes) never hold a message (owner, 2026-12-08):

- **Non-urgent** messages and cards sent during quiet hours go out at once **without sound**
  (Telegram's `disable_notification`: the message arrives silently, with no alert on the phone).
- **Urgent** cards notify normally, at any hour. `urgent` is set by the `ask` step of a definition or
  by the code that creates the card; structural cards, incidents, reminders and the "Coordinator
  paused" message are not urgent.
- **Expiry of a card** is an absolute time fixed when the card is created: one hour after creation,
  except a **non-urgent card created during quiet hours**, which expires **one hour after quiet
  hours end**. Example: created at 23:00, quiet hours end at 08:00, it expires at 09:00; created at
  07:30, it expires at 09:00; created at 21:45, it expires at 22:45 and, if sent after 22:00, arrives
  silently. An urgent card created at 23:00 expires at 00:00.
- A run waiting for such a card waits overnight without holding a worker (zoom 1 section 4); a
  `queued` workflow keeps its turn meanwhile.
- Card edits and button acknowledgements are never affected by quiet hours: they make no sound
  anyway.

**Digest**: a coordinator workflow scheduled at 08:00 local by default (catch-up: one run). Its first
step is a deterministic read tool returning activity counts per workflow, open owner tasks, open
suggestions (unexpired only), blocked tasks, open incidents, rejected mails not yet dismissed and
sources that couldn't check; an LLM step writes the text; if that step fails, a fixed template
sends the same data. Sent to General.

### 5.4 Dead or changed destinations

A **destination** is a (group, topic) pair. It is **dead** when Telegram answers that the chat or
topic does not exist, is closed, or that the bot lost its rights; it is **changed** when the owner
sets another group in settings or a persona's topic binding changes.

- The outbox row ends *failed*; it is **never forwarded** elsewhere with its original text or
  buttons: other members of a group may read General, and the original destination was chosen for a
  reason.
- At most **one repair notice** per dead destination and day goes to the **verified owner
  destination**: General of the configured group, as long as the hourly rights check passes. It
  holds no content: "A message for topic Budget could not be delivered. Open the web app." If General
  itself is dead, there is no Telegram notice; the web health and a banner show it.
- A **card** whose message could not be delivered stays pending and fully answerable in the web app
  until it expires.
- After a group change, the button tokens of messages in the old group are refused (they are bound
  to group, topic and message, zoom 6 section 4); pending cards stay answerable on the web and are
  not resent to the new group.
- A send whose outcome is unknown is never retried, to any destination.

### 5.5 Topics

A persona definition names its topic (zoom 3 section 4); the thread id Telegram assigns is stored
outside the definition, in the Telegram tables, as the binding thread id ↔ persona **(assumption,
zoom 3)**. On activation the engine creates the forum topic (`createForumTopic`), a non-idempotent
effect: a timeout leaves the binding *in doubt*, never retried; one incident tells the owner, who
checks the group and either asks the engine to create it again (`POST /personas/{id}/topic/create`,
which may produce a duplicate if the first one existed) or renames the existing topic himself.
Until the binding exists, the persona's messages are dead-destination messages (section 5.4).
Disabling or deleting the persona **closes** the topic, keeping its history. The topics of the
2026-12-02 deployment are imported as bindings.

### 5.6 Health

Shown with the inputs: last successful poll, last successful send, bot admin rights (checked at
start and every hour), dropped updates, ambiguous sends, dead destinations, bindings in doubt. A
poller that cannot reach Telegram reports *couldn't check* with its last success.

## 6. Secret entry page

**Not built.** Replaced by Administration › Secrets, in a paired browser
([ADR 0031](../../adr/0031-named-secrets.md)). ADR 0033 keeps a one-time link for later.

The page where the owner types a secret value, so that it never passes through a chat (product 7.5).

- **A paired browser is required** (owner): the link is posted in General, where other group members
  could open it and plant their own token. Unpaired, `GET` shows "pair this browser first" with the
  command to run, and `POST` is refused.
- `GET /secret-entry/{token}` renders the form and consumes nothing, so a link preview or a prefetch
  is harmless; previews are disabled on the Telegram message anyway (section 5.2).
- `POST` with the paired session, the CSRF header and the allowed `Origin` encrypts the value and
  records the secret **and** consumes the token in one transaction. A **refused** `POST` (unpaired
  browser, value shorter than 12 characters, zoom 6 section 6.3) consumes nothing: the owner can
  correct and submit again.
- The token is bound to (secret name, owner) and expires after 30 minutes. It authorizes that one
  write, not a login. A `POST` after consumption is `410 gone`. The page never returns a value.
- Inside the web conversation the same form is shown inline, through the same endpoint.

## 7. Settings

**As built.** Different. Most settings are files edited from the page: `config/assistant.json` (time zone,
automatic tasks, backups), `config/telegram.json` and `config/persona-mcp.json`. The model catalogue, the role
assignments and the retention are in `engine.db`
([ADR 0027](../../adr/0027-administration-providers-models.md)). The listen address and the public origin
are options of `assistant serve`. There is no `settings` command, no price and no budget.

### 7.1 Where settings live

- Settings are rows of the `setting` table in `engine.db` (zoom 2), each with the settings
  `revision`. They are edited only from the paired web app and from an **offline command line**
  (`assistant settings get|set`, same validation, refused while the engine runs), the recovery path
  for a setting that locks the owner out (a wrong public origin). The coordinator can read settings,
  never write them **(default)**: settings are not structural changes, but they can widen exposure
  or budgets.
- The proof-of-concept `assistant.json` is read **once**, at the first start on an empty `setting`
  table, to seed it; afterwards it is ignored with a log line naming it **(default)**.
- What must exist before the database opens stays outside: home directory, systemd credentials
  (vault key, bot token, bearer token).
- Per-persona values (tools, budget, topic) live in the persona definition; settings hold the
  defaults for new personas (zoom 3 section 4).

### 7.2 Contents

| Section | Keys and defaults | Applies |
| --- | --- | --- |
| Models | model per role: coordinator, decision model, default persona model, extraction; provider endpoints; checked against the provider catalogue | new sessions and runs |
| Provider keys | one secret per provider, owner kind **connector** (zoom 2 section 3), entered through section 6; shown as set / unset. encrypted in the assistant vault; available only to trusted provider transport | new sessions and runs |
| Prices | per model, input and output price per million tokens, as a decimal string with at most 6 decimals (`"0.075"` EUR), stored as integer micro-units (75 000); a call's cost is rounded up to the micro-unit; a model without a price is refused (zoom 4 section 5.1) | live |
| Budgets | defaults for new personas (daily cost, tasks per hour, per-task ceiling); coordinator system budget; simulation budget; all in micro-units | live; defaults only for new personas |
| Engine | workers 4; task sessions 2 per persona, 4 in total; run allowance 180 s; N1 ceilings | workers: restart; others live |
| Time | time zone `Europe/Paris`; quiet hours 22:00–08:00 | live |
| Telegram | owner user id, group id, enabled; bot identity read from Telegram (`getMe`) | live (the poller rereads) |
| Retention | contents 30 days, backups 7 nights | next purge or backup |
| Network | listen address `127.0.0.1`, port 8711, public origin (empty: derived, section 3.3), trusted proxies | restart |
| Appearance | theme, density | live, shared by all browsers |

The bot token is a service credential outside the vault (zoom 6 section 6.1): the page shows only
whether it is present and which bot it answers as; replacing it means replacing the credential and
restarting. Topics are shown read-only, linked to their personas.

**Deviation from story 15.** Story 15 asks for settings changeable "without restarting by hand". The
worker count and the network keys (listen address, port, public origin, trusted proxies) apply only
after a restart, because they size the worker pool and rebind the listener the owner is using; a
wrong value applied live could cut the owner off mid-edit. `GET /settings` lists such changes in
`pending_restart` until the next start.

### 7.3 Writing

`PATCH /settings` carries a set of key changes and `If-Match` on the settings revision. All keys are
validated first; then one transaction writes them, bumps the revision, appends an audit row per key
(who: browser session or command line; when; old and new value, or `changed` for a secret
reference) and a `settings` change log row.

```mermaid
flowchart LR
    req["PATCH /settings<br/>If-Match: revision"] --> val{"Every key valid?"}
    val -- no --> e422["422 with items"]
    val -- yes --> cas{"Revision current?"}
    cas -- no --> e412["412 with current settings"]
    cas -- yes --> tx["One transaction:<br/>rows, revision+1,<br/>audit, change log"]
    tx --> live["live: components reread"]
    tx --> next["next use: new sessions, runs"]
    tx --> restart["restart: listed in pending_restart"]
```

Validation examples: an IANA zone name (`Europe/Paris`, not `CET+1`); quiet hours with start ≠ end; a
non-loopback listen address requires a public origin and trusted proxies; trusted proxies are
addresses or CIDR blocks; prices are non-negative decimals with at most 6 decimals; a model must exist
in the catalogue and offer the API its role needs (WithNav's assignment check is the base).

## 8. Cross-chapter dependencies

**Historical**, 2026-12-08.

| Chapter | Shared contract |
| --- | --- |
| [Product](../assistant-engine.md) and [execution](01-execution-core.md) | Quiet delivery is silent, not deferred. Non-urgent cards created during quiet hours expire one hour after quiet hours end. Queued outbox entry is commit 1; uncertain sends are not resent. |
| [Storage](02-data-and-storage.md) | Durable change log, request keys, settings revisions and audit, card bindings, and Telegram topic doubt state. |
| [Definitions](03-definitions.md) | `urgent` on `ask`, topic names in definitions and thread bindings outside them, one stale-base recheck for both answer paths. |
| [Dispatcher](04-kanban-and-dispatcher.md) | Only the dispatcher enters running. Paused personas give the fixed reply; digest reads do not mutate tasks. |
| [Rights](06-rights-guard-secrets.md) and [inputs](07-inputs-and-apis.md) | Paired secret entry; web bearer reads only; source credentials are separate. Rejected mail is review/dismiss only, with no raw mail stored. |
| [N2](08-n2-extensions.md) | Creation and updates are web-only; escalation cards bind the operation digest. |
| [Software architecture](09-software-architecture.md) | Host owns gateway, web and settings. Harness streams `conversation.delta`; a cut turn leaves no partial assistant message. |

## 9. Checks

This is what the design wanted proven, not a list of existing tests.

### Credentials and routes (section 3.3)

| Contract | Proof |
| --- | --- |
| No HTTP route mints a pairing code; a bearer token cannot obtain a paired session | bearer calls `POST /api/v1/pair` (`404`), then tries the exchange with a guessed code and a consent route: no cookie, `403 owner_only` |
| Every mounted route has a class; an unclassified route is not reachable | enumerate the router against the route table |
| A bearer token reads, and is refused on every owner route | each owner route with the bearer: `403 owner_only` |
| A browser mutation without the CSRF header, without `Origin`, or with a foreign `Origin` is refused | three requests per mutation route |
| The derived origin is used when no public origin is set | default listen address, `Origin: http://127.0.0.1:8711` accepted, another port refused |
| The input API accepts only source credentials | bearer token and browser cookie on `POST /api/v1/events`: `401` |

### Web API (sections 3.1, 3.2, 3.4)

| Contract | Proof |
| --- | --- |
| A mutation without `If-Match` is `428`; a stale one is `412` with the current state | two browsers editing the same task and the settings |
| A creating mutation retried with its idempotency key creates nothing new | repeat `POST /tasks`; same key, other body: `422` |
| The owner cannot move a task to running; moving a running task fences its session | `PATCH` state running: `409`; move a running task to done, the session's next write is refused |
| A simulation whose recomputed bound exceeds the estimate does not start | change a step budget between estimate and start: `409 estimate_changed` |
| No secret value appears in any response, stream event or audit row | set a secret, scan every response and the audit |
| Text derived from outside data carries its provenance | task created from a mail: `provenance: external` |

### Stream (section 3.5)

| Contract | Proof |
| --- | --- |
| A stream event's payload equals the list item for the same revision | compare each published item with `GET /tasks` at that revision |
| Only committed changes are published; ephemeral events carry no id | roll back a mutation; reconnect in the middle of a reply |
| Pages read at different watermarks merge without loss or double application | change tasks between page 1 and page 2, stream from page 1's watermark |
| An item leaving a filter is removed; a deleted entity is published as deleted | move a task out of *waiting*; delete a draft |
| An old or foreign cursor gets `resync_required` without id, then the stream closes | cursor past retention, cursor of a replaced stream, cursor ahead |
| A conversation notification lost in a crash is repaired at startup | crash between the harness commit and the change log row |

### Conversations (section 2)

| Contract | Proof |
| --- | --- |
| General and the web share one coordinator conversation; replies go to the triggering surface | message from each surface, then read the web thread |
| A reply cut by a crash is not resumed and leaves one notice on the right surface | kill the engine during a streamed reply |
| A paused persona answers with its fixed reply and calls no model | pause, write in its topic; fake model counts calls |

### Cards (section 4)

| Contract | Proof |
| --- | --- |
| One card, one accepted answer, across surfaces | simultaneous web and Telegram answers; the loser gets `409` or a toast naming the winner |
| Every card kind carries a binding; an answer with another binding is refused | each kind; answer with a stale binding |
| Approval of a structural change rechecks the base and rights atomically on both surfaces | move the active version between proposal and approval, from each surface |
| A withdrawn card names its replacement | edit the draft, answer the old card: `409 card_withdrawn` with `replaced_by` |
| Expiry is judged at processing time | answer at minute 59 processed at minute 61 |
| Web-only cards cannot be answered on Telegram | owner edit activation, N2 creation and N2 update: no Telegram message, a forged callback is refused |
| The Telegram message is edited to its final state | answer on the web, expiry, replacement, cancelled run |
| An oversized card stays approvable from Telegram and shows the same short digest as the web | definition with a long diff |

### Telegram (section 5)

| Contract | Proof |
| --- | --- |
| Only the owner in the configured group is heard | another member, a bot, a private chat |
| An update is processed once across a crash | crash after the inbox commit, before and after the reply |
| An unbound topic gets one fixed reply and no model call | message in a topic without persona |
| The button acknowledgement is never delayed | 30 messages queued, then a button press: acknowledged at once |
| Queued intent requires live guard + commit 1 at dispatch; an unknown outcome is never blindly resent | revoke while queued and after transition to sending; restart with queued and sending rows and check fake API calls |
| Markdown is escaped or converted; a parse failure falls back to plain text once | model text with `<script>`, unbalanced markers |
| Long messages are split in UTF-16 units into valid parts, in order; a failed part stops the rest | 10,000-character reply with emoji and a long preformatted block; fail part 2 |
| `429` waits for `retry_after`; pacing stays under 20 per minute; edits go first | burst of 50 messages with card edits among them |
| A send timeout is never resent and yields one incident | fake Bot API accepting then timing out |
| A dead destination gets one content-free repair notice, never the original; its card stays answerable on the web | delete a topic on the fake Bot API; delete General too |
| After a group change, old buttons are refused and pending cards stay answerable on the web | change the group id, press an old button |
| A topic creation in doubt is not retried and yields one incident | fake Bot API timing out on topic creation |

### Quiet hours and digest (section 5.3)

| Contract | Proof |
| --- | --- |
| At night a non-urgent message goes out silently; an urgent card notifies | fake Bot API records the silent flag at 23:00 for both |
| A non-urgent card created during quiet hours expires one hour after quiet hours end; an urgent one an hour after creation | cards at 21:45, 23:00, 07:30, urgent at 23:00; a daylight-saving night |
| A run waiting overnight for its card holds no worker | four overnight cards with four workers, a fifth run proceeds |
| The digest falls back to its template when the model fails and lists no expired suggestion | failing fake model; suggestion expired overnight |

### Rejected mail and secret entry (sections 3.6, 6)

| Contract | Proof |
| --- | --- |
| Rejected and unreadable mails are listed with reference, reason and header preview, never a body | one of each; scan the response |
| Dismissing, reloading and polling again create no event and no run | dismiss, reload, run the connector twice; count events and runs |
| Secret entry: `GET` consumes nothing; a refused `POST` consumes nothing; one accepted `POST`; then `410` | `GET`; unpaired `POST`; 8-character value; valid `POST`; `POST` again |

### Settings (section 7)

| Contract | Proof |
| --- | --- |
| A settings write is all-or-nothing, audited, and restart keys are listed until restart | batch with one invalid key; change the port |
| `assistant.json` seeds the table once and is ignored afterwards | first start with the file; edit it; second start |
| The offline command line refuses to run while the engine runs and validates like the web | start the engine, run it; invalid zone offline |
| Prices below a cent are counted exactly; a model without a price is refused | price `"0.000150"`, 1,000 tokens; unknown model |
