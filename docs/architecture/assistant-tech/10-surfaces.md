# Technical specification 10: surfaces

Status: **Draft**, 2026-12-07, not reviewed yet. Product specification:
[assistant-engine.md](../assistant-engine.md) (sections 3.6, 5.3, 6.3, 7.5, 10; stories 6, 7, 10, 15).
Wire rules: [zoom 7](07-inputs-and-apis.md) section 6. Owner identity, cookies and exposure:
[zoom 6](06-rights-guard-secrets.md) sections 4 and 5.

Scope: the contracts of the three places where the owner meets the engine: the **web app API**, the
**Telegram gateway** and the **settings**. Screens, layout and frontend code are out of scope: this
document says what the server guarantees, whatever the screens look like.

Labels used below: **(default)** is a routine technical choice made here, revisable without the
owner; **(assumption)** is something this chapter relies on and another chapter must confirm;
**(pending)** depends on an owner decision not taken yet (section 9).

## 1. One engine, two surfaces

Both surfaces are thin: they authenticate the owner, turn his gestures into engine commands and
render engine state. Neither holds state of its own beyond delivery bookkeeping (Telegram offset and
outbox, browser sessions). A card, a task or a conversation message exists once in `engine.db`; each
surface shows it.

```mermaid
flowchart LR
    owner(("Owner"))
    subgraph TG["Telegram gateway"]
        poll["Poller<br/>(one getUpdates)"]
        out["Outbox sender<br/>(pacing, quiet hours)"]
    end
    subgraph WEB["Web app API"]
        http["HTTP + JSON<br/>/api/v1"]
        sse["SSE stream<br/>(committed changes)"]
    end
    subgraph ENGINE["Engine"]
        conv["Conversations<br/>(coordinator, personas)"]
        cards[("Cards")]
        kanban[("Kanban")]
        settings[("Settings")]
        log[("Change log")]
    end
    owner <--> TG
    owner <--> WEB
    poll -- "owner message, card answer" --> conv
    poll --> cards
    http --> conv
    http --> cards
    http --> kanban
    http --> settings
    conv -- "reply, card, notice" --> out
    cards --> out
    ENGINE --> log --> sse
```

## 2. Coordinator conversation and persona topics

- **One coordinator conversation** is shared by the web app and Telegram General **(default)**: a
  message from either surface becomes the next turn of the same harness session, labeled with its
  surface. The reply goes to the surface of the message that triggered the turn; the web thread
  shows every message from both surfaces. A reply to a web message is not copied to General
  (product principle: no nagging).
- A message that arrives while a turn runs is queued as the next turn (the harness bus's next-turn
  delivery, already used by persona hosts).
- **Persona topics** are on Telegram only. The web app does not show persona conversations in the
  first version **(default)**; their effects show up as tasks, runs and outputs.
- **A paused persona still answers its owner** in its topic **(default)**: a pause stops background
  work (tasks, linked workflows, zoom 4 section 5.4); the owner's own message is consent to spend,
  as for the coordinator (zoom 4 section 5.3). The cost is counted in the persona's usage.
- Web reply streaming: partial text and tool progress are **ephemeral SSE events without an id**,
  never replayed; the final message is a committed change with an id. A reconnect therefore loses
  only the typing animation, never the reply.

## 3. Web app API

### 3.1 Conventions

| Topic | Rule |
| --- | --- |
| Base path | `/api/v1/` **(assumption, zoom 7)**. The proof-of-concept routes under `/v1/` are replaced, not kept beside it. |
| Requests | JSON; unknown fields and duplicate keys refused (same rule as the input API) |
| Responses | JSON; clients ignore unknown fields, so adding a field is not a new version |
| Types | generated TypeScript from Rust DTOs, checked in CI (zoom 7) |
| Ids | opaque strings; the client never parses them |
| Time | RFC 3339 in UTC on the wire; the client renders in the configured time zone, read from settings |
| Money | integer minor units plus ISO 4217 currency (`{"amount": 8200, "currency": "EUR"}`) |
| Lists | cursor pagination (`?cursor=&limit=`), default 50, maximum 200; every list carries the stream `watermark` of its read snapshot (zoom 7) |
| Concurrency | a revisioned resource returns `ETag: "<revision>"`; a mutation sends `If-Match`. Missing: `428`; stale: `412` with the current representation |
| Retries | creating mutations (send a message, create a task, start a simulation) take an `Idempotency-Key` header. The same key and body within 24 hours returns the first response; the same key with another body is `422` |
| Untrusted text | the server never returns HTML. A field holding Markdown says so (`"format": "markdown"`); every text derived from outside data carries `provenance` (`owner`, `persona`, `workflow`, `external`), so a screen can mark mail-derived text as an observation, never an instruction (zoom 4 section 1) |
| Secrets | never returned. A secret appears as name, scope, expiry and `set` / `unset` |

### 3.2 Errors

Errors use RFC 9457 problem details (`application/problem+json`) with a stable `code`
**(default)**. Validation errors list `{code, path, step_id, message}` items, the diagnostics shape of
zoom 3 section 3.

| Status | `code` examples | When |
| --- | --- | --- |
| 400 | `malformed` | bad JSON, unknown field |
| 401 | `unauthenticated` | no or expired credential |
| 403 | `csrf`, `origin`, `consent_required` | missing CSRF header, foreign origin, a consent action by bearer |
| 404 | `not_found` | |
| 409 | `card_not_pending`, `card_changed`, `stale_base`, `transition_refused` | the state moved under the request |
| 412 / 428 | `stale_revision` / `revision_required` | `If-Match` mismatch / absent |
| 422 | `invalid` | validation failed (with items) |
| 503 | `writer_unavailable`, `disk_floor` | with `Retry-After` (zoom 2 section 7) |

### 3.3 Credentials and route classes

| Class | Examples | Public | Bearer token | Paired browser |
| --- | --- | --- | --- | --- |
| Public | `GET /api/v1/health` (liveness only), `POST /api/v1/pair/exchange`, `GET /secret-entry/{token}` | yes | — | — |
| Machine | `POST /api/v1/pair` (mint a pairing code, as `nav web` does) | no | yes | no |
| Read | every `GET`, the SSE stream | no | yes | yes |
| Owner action | send a message, create or move a task, cancel a run, pause a persona, start a simulation, check a source now | no | no | yes + CSRF |
| Consent | answer a card, propose or activate an owner edit, write settings, release a rejected mail **(pending)**, revoke a right **(pending)**, `POST /secret-entry/{token}` **(pending: paired or not)** | no | **never** | yes + CSRF |

Mutations from the browser carry `X-Assistant-Request: 1` and an `Origin` equal to the configured
public origin (zoom 6 section 5). The bearer token is the service's machine credential: it never
answers a card or writes a setting (zoom 6 section 4), so a leaked script token cannot consent.

### 3.4 Resources

One line per screen of product section 10.2.

| Screen | Endpoints | Notes |
| --- | --- | --- |
| Conversation | `GET /conversation?before=`, `POST /conversation/messages` | `202` with the message id; the reply arrives on the stream |
| Kanban | `GET /tasks?state=&assignee=&category=`, `GET /tasks/{id}`, `POST /tasks`, `PATCH /tasks/{id}` | the owner follows zoom 4's transition table: he may move a task to *to do* with wake reason `owner`, never to *running* (`409 transition_refused`) |
| Cards | `GET /cards?state=pending`, `GET /cards/{id}`, `POST /cards/{id}/answer` | section 4 |
| Workflows | `GET /workflows`, `GET /workflows/{id}`, `GET /workflows/{id}/versions/{v}`, `GET /workflows/{id}/diff?from=&to=`, `POST /workflows/{id}/drafts`, `POST /workflows/{id}/disable`, `POST /workflows/{id}/enable` | a draft returns `422` with diagnostics or `201` with its change and its web-only card (zoom 3 section 5, owner edits); the graph is computed by the server from the nested blocks |
| Simulations | `POST /workflows/{id}/simulations/estimate`, `POST /workflows/{id}/simulations`, `GET /simulations/{id}` | the start request carries `max_cost` from the estimate; a higher recomputed bound is `409` |
| Runs | `GET /runs?workflow=&state=`, `GET /runs/{id}`, `POST /runs/{id}/cancel` | path, decisions, masked node results, effects with outcome; sensitive workflows show what zoom 1 section 9 keeps |
| Personas | `GET /personas`, `GET /personas/{id}`, `GET /personas/{id}/memory`, `PUT /personas/{id}/memory/{file}`, `POST /personas/{id}/pause`, `POST /personas/{id}/resume` | tools and budget are read from the definition; changing them is a definition draft with a card. Memory files are not part of the definition (zoom 3 section 4) and need no card |
| Rights | `GET /grants?holder=&target=` | revoke: section 9 |
| Inputs | `GET /inputs`, `GET /inputs/{id}`, `POST /inputs/{id}/check`, `GET /event-conflicts` | health as *checked* or *couldn't check* with the last success, never a blank (product 3.3) |
| Rejected mails | `GET /rejections`, `POST /rejections/{id}/dismiss`, `POST /rejections/{id}/release` **(pending)** | reference and sanitized reason only (zoom 7 section 5) |
| Secrets | `GET /secrets`, entry page of section 6 | names only |
| Extensions | `GET /extensions/{id}/proposal` | declarations, diff, test results, authorizations; approval is a web-only card. **Contents follow [zoom 8](08-n2-extensions.md)**, drafted in parallel |
| Settings | `GET /settings`, `PATCH /settings`, `GET /settings/audit`, `POST /settings/telegram/test` | section 7 |
| Session | `GET /session`, `POST /logout` | as today's pairing (cookie, 30 days) |
| Stream | `GET /stream` | section 3.5 |

### 3.5 Stream

The SSE stream follows zoom 7 (snapshot watermark, `Last-Event-ID`, `resync_required`). Committed
change types **(default)**: `task.changed`, `card.changed`, `run.changed`, `workflow.changed`,
`persona.changed`, `source.health`, `conversation.message`, `rejection.changed`,
`settings.changed`. Each carries the **list-item DTO** of the changed entity, so a list updates without
a second request; details are fetched on demand. Ephemeral types without id: `conversation.delta`,
`conversation.activity`, heartbeat.

How long the change log is kept is **zoom 2's choice (assumption: at least 24 hours)**; a client
behind it gets `resync_required`.

## 4. Cards on both surfaces

### 4.1 One card, two renderings

A card row (zoom 2) is rendered from one DTO: title, context blocks with provenance, the request,
for a structural change its diff summary, rights delta, affected readers and the **first 8 hex
digits of the change hash**, up to 4 options, `urgent`, `expires_at`, state, and the answer with its
surface. Both surfaces show the same short hash, so the owner can check that Telegram and the web
show the same change.

| Card kind | Telegram | Web |
| --- | --- | --- |
| Structural change asked through the coordinator | General | yes |
| `ask` step of a run | the linked persona's topic, General if it has none | yes |
| Run-time N2 call needing approval | as an `ask` step | yes |
| Owner edit activation (zoom 3 section 5) | no: the owner is at the web screen | only |
| N2 extension creation (product 8) | no | only |

On Telegram, a card that does not fit one message (4096 characters) shows the summary, the rights
delta, the short hash and a **URL button to the web card**; approval from Telegram stays possible
(zoom 3 section 6, owner 2026-12-03). Outside text inside a card is quoted and introduced by its
source ("From mail:").

### 4.2 Answering

`POST /cards/{id}/answer` carries `{option, change_hash}`. One transaction accepts it only if the
card is pending, its hash is the one the owner saw and `expires_at` is still ahead **when the answer
is processed** (zoom 6 section 4). The Telegram callback applies the same check through the card's
token. The loser of a race gets `409 card_not_pending` with the winning answer and its surface; the
Telegram loser gets a toast saying where it was answered.

```mermaid
sequenceDiagram
    participant E as Engine
    participant TG as Telegram gateway
    participant B as Browser (paired)
    actor O as Owner

    E->>E: card committed (pending, expires_at)
    E->>TG: outbox: card message with option tokens
    E-->>B: SSE card.changed (pending)
    alt answered on Telegram
        O->>TG: button press
        TG->>E: callback: owner, group, topic, message, token
        E->>E: one transaction: pending? same hash? before expiry? record answer
        TG->>O: answerCallbackQuery, edit message: "Approved"
        E-->>B: SSE card.changed (approved, telegram)
    else answered on the web
        O->>B: choose an option
        B->>E: POST answer {option, change_hash}
        E->>E: same transaction
        E->>TG: outbox: edit message, remove buttons
    end
    Note over E: a later answer on the other surface gets 409 or a toast
```

### 4.3 After the answer

The Telegram message is **edited**, never deleted, to show the final state and lose its buttons:
answered (by which surface), expired ("counts as refusal"), or withdrawn ("replaced by a newer
request", followed by the new card). An edit is idempotent ("message is not modified" counts as
success); a failed edit (the owner deleted the message) never changes the card.

## 5. Telegram gateway

The current hand-written gateway on `reqwest` is kept (prior-art verdict, 2026-12-02): long polling,
inbox with the offset advanced in the same transaction, outbox with
queued / sending / sent / ambiguous / failed states, card tokens, repair targets.

### 5.1 Inbound

- One poller per bot (Telegram allows one pending `getUpdates`). `allowed_updates`: `message`,
  `callback_query`, `my_chat_member` (to see the bot lose its admin rights) **(default)**.
- Only the configured owner, a non-bot sender, in the configured group, is heard. Other senders,
  private chats with the bot and edited messages are dropped, counted in health, never routed.
- Routing: General → coordinator; a topic bound to a persona → that persona; an unbound or
  closed-persona topic → one fixed reply, no model call.
- Content **(assumption: first version)**: text, and photos passed to the session as images within
  the harness's attachment limits. Other media get a fixed reply ("not supported yet").

```mermaid
flowchart TD
    upd["Update (getUpdates)"] --> tx["One transaction:<br/>inbox row + offset"]
    tx --> who{"Owner, non-bot,<br/>configured group?"}
    who -- no --> drop["Dropped, counted in health"]
    who -- yes --> cb{"Button press?"}
    cb -- yes --> card["Card answer check<br/>(section 4.2)"]
    cb -- no --> where{"Thread"}
    where -- "General" --> coord["Coordinator conversation<br/>(shared with the web)"]
    where -- "bound topic" --> persona["Persona conversation"]
    where -- "unbound topic" --> fixed["Fixed reply, no model"]
```

### 5.2 Outbound

- **Formatting** **(default)**: model and engine text is rendered from a small Markdown subset to
  Telegram HTML (bold, italic, code, preformatted, links with `https` only); everything else is
  escaped. A `400` "can't parse entities" is a definite failure before delivery, so the same outbox
  row is retried once as plain text.
- **Long messages** are split at paragraph boundaries into parts of at most 4096 characters, one
  outbox row per part (key: message key + part number), sent in order. A part that fails stops the
  following ones; the conversation in the web app still holds the whole text.
- **Link previews** are disabled on every message (zoom 6 section 6.4).
- **Pacing**: at most 20 messages per minute to the group **(default, Telegram's group limit)**;
  `429` waits for `retry_after`. Order is kept per topic; across topics urgent cards go first.
- **Doubt**: a send that times out is `ambiguous` and is never resent; one incident (zoom 1 section
  6.2). Card answers stay safe because a card applies one accepted answer, whatever the number of
  messages.
- **Dead targets**: a missing or closed topic is a definite failure; the message goes once to General
  with a prefix naming the topic, and the topic is listed as a repair target in health.

```mermaid
stateDiagram-v2
    [*] --> Queued: committed with the change that caused it
    Queued --> Held: quiet hours, not urgent
    Held --> Queued: quiet hours end, still relevant
    Held --> Dropped: superseded (card withdrawn, task closed)
    Queued --> Sending: pacing allows
    Sending --> Sent
    Sending --> Failed: definite error
    Sending --> Ambiguous: timeout, never resent
    Failed --> Queued: plain-text retry or General fallback, once
    Sent --> [*]
    Dropped --> [*]
    Failed --> [*]
    Ambiguous --> [*]: one incident
```

### 5.3 Quiet hours and the digest

- Quiet hours (default 22:00–08:00 local, settings) hold every outbound message except **cards
  marked urgent** (product 10.1). Two routine exceptions **(default)**: a reply to an owner message
  received in the last 30 minutes, and a card caused by the owner's own request in that window, go
  out at once: the owner is awake and waiting.
- `urgent` is set by the `ask` step of a definition, or by the code that creates the card;
  structural cards and incidents are not urgent by default.
- At the end of quiet hours, held messages are rechecked before release: a withdrawn or answered
  card, a reminder whose task closed or moved (zoom 4 section 6) is dropped.
- **Non-urgent cards created during quiet hours**: their one-hour expiry would lapse before
  delivery. Handling is **pending** (section 9, decision A); this draft holds them and starts the hour
  at delivery.
- **Digest**: a coordinator workflow scheduled at 08:00 local by default (catch-up: one run). Its
  first step is a deterministic read tool returning activity counts per workflow, open owner tasks,
  open suggestions (unexpired only), blocked tasks, open incidents and sources that couldn't check;
  an LLM step writes the text; if that step fails, a fixed template sends the same data. Sent to
  General.

### 5.4 Topics

A persona definition names its topic (zoom 3 section 4). On activation the engine creates the forum
topic (`createForumTopic`, a non-idempotent effect) and stores the binding (thread id ↔ persona) in
the Telegram tables; disabling or deleting the persona **closes** the topic, keeping its history
**(assumption: zoom 3 keeps the topic name in the definition and the thread id outside it)**. The
deployment of 2026-12-02 already has bound topics; they are imported as bindings.

### 5.5 Health

Shown with the inputs: last successful poll, last successful send, bot admin rights (checked at
start and every hour), dropped updates, ambiguous sends, repair targets. A poller that cannot reach
Telegram reports *couldn't check* with its last success.

## 6. Secret entry page

- `GET /secret-entry/{token}` renders a form; it consumes nothing (a link preview or a prefetch is
  harmless). `POST` consumes the token, encrypts the value and records the secret in one
  transaction; values shorter than 12 characters are refused (zoom 6 section 6.3).
- The token is bound to (secret name, owner) and expires after 30 minutes. It authorizes that one
  write, not a login. Whether the `POST` also requires a paired browser is **pending** (zoom 6
  decision 3); this draft requires it.
- Inside the web conversation the same form is shown inline, through the same endpoint.
- The page returns no value, ever; a second `POST` with the same token is `410 Gone`.

## 7. Settings

### 7.1 Where settings live

- Settings are rows of the `setting` table in `engine.db` (zoom 2), edited only from the paired web
  app and from an **offline CLI** (`assistant settings get|set`, same validation, refused while the
  engine runs) for recovery from a setting that locks the owner out. The coordinator can read
  settings, never write them **(default)**: settings are not structural changes, but they can widen
  exposure or budgets.
- The proof-of-concept `assistant.json` is read once at first start to seed the table, then ignored
  with a log line **(default)**.
- What must exist before the database opens stays outside: home directory, systemd credentials
  (vault key, bot token, bearer token).
- Per-persona values (tools, budget, topic) live in the persona definition, not in settings;
  settings hold the defaults for new personas (zoom 3 section 4).

### 7.2 Contents

| Section | Keys and defaults | Applies |
| --- | --- | --- |
| Models | model per role: coordinator, decision model, default persona model, extraction; provider endpoints; checked against the provider catalogue | new sessions and runs |
| Provider keys | one secret per provider, entered through section 6; shown as set / unset **(assumption: zoom 6 adds a `provider` owner kind)** | new sessions and runs |
| Prices | per model: input and output price per million tokens; a model without a price is refused (zoom 4 section 5.1) | live |
| Budgets | defaults for new personas (daily cost, tasks per hour, per-task ceiling); coordinator system budget; simulation budget | live; defaults only for new personas |
| Engine | workers 4, task sessions 2 per persona and 4 in total, run allowance 180 s, N1 ceilings | workers: restart; others live |
| Time | time zone `Europe/Paris`; quiet hours 22:00–08:00 | live |
| Telegram | owner user id, group id, enabled; bot identity read from `getMe` | live (the poller rereads) |
| Retention | contents 30 days, backups 7 nights | next purge or backup |
| Network | listen address `127.0.0.1`, port, public origin, trusted proxies | restart |
| Appearance | theme, density | live, shared by all browsers |

The bot token is a service credential outside the vault (zoom 6 section 6.1): the page shows only
whether it is present and which bot it is; replacing it means replacing the credential and
restarting. Topics are shown read-only, linked to their personas.

### 7.3 Writing

`PATCH /settings` carries a set of key changes and `If-Match` on the settings revision. All keys
are validated first; one transaction writes them, bumps the revision, appends an audit row per key
(who: browser session or CLI; when; old and new value, `changed` for secret references) and a
`settings.changed` stream entry. Keys whose class is `restart` are listed in `pending_restart` by
`GET /settings` until the next start.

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

Validation examples: an IANA zone name; quiet hours with start ≠ end; a non-loopback listen
address requires a public origin and trusted proxies; trusted proxies are addresses or CIDR blocks;
prices are non-negative integers; a model must exist in the catalogue and offer the API its role
needs (WithNav's assignment check is the base).

## 8. Cross-chapter dependencies

| Chapter | What this chapter needs from it |
| --- | --- |
| [Zoom 1](01-execution-core.md) | quiet-hours hold of a card and its absolute expiry (decision A); a held outbox message is not yet an effect: commit 1 happens when it leaves the hold |
| [Zoom 2](02-data-and-storage.md) | tables or columns: change log and its retention, idempotency keys (24 h), settings revision and audit, outbox `not_before` and priority, Telegram topic bindings, card surfaces (`web_only`) |
| [Zoom 3](03-definitions.md) | `urgent` on `ask` steps; the persona's topic as a name, the thread id outside the definition |
| [Zoom 4](04-kanban-and-dispatcher.md) | the digest's read tool; the "Coordinator paused" fixed message follows quiet hours |
| [Zoom 6](06-rights-guard-secrets.md) | its three pending decisions (revoke gesture, shell for personas, paired secret entry); a `provider` owner kind for provider keys |
| [Zoom 7](07-inputs-and-apis.md) | proposed and **not yet reviewed**: base path, SSE replay and DTO generation are taken from it and follow its review |
| [Zoom 8](08-n2-extensions.md) | drafted in parallel, not reconciled here: the extension creation page's contents (declarations, diff, tests, authorizations) |
| Zoom 9 | where the gateway, the web API and the settings code live; reuse of the harness's turn streaming for `conversation.delta` |

## 9. Owner decisions

**Pending here**

- **A. Non-urgent cards during quiet hours.** A card created at 23:00 would expire at 00:00, before
  the owner sees it at 08:00, and count as a refusal. Options: (1) hold it and start its hour at
  delivery: the run waits overnight (no worker held; a `queued` workflow keeps its turn);
  (2) send it silently at once and let it expire, the digest listing it with "ask again";
  (3) hold it and let it expire anyway. **Recommendation: (1)**: the hour is meant as an hour of the
  owner's attention, and most event-driven cards come from mail that arrives at any hour. It
  stretches the "pause at most one hour" of product section 2.3 overnight.
- **B. Releasing a rejected mail.** Today review only says "the owner reviews it". Options:
  (1) review only: dismiss, the owner handles the mail himself; (2) also *release*: the engine
  fetches the mail again from Thunderbird (if it still exists), extracts its fields and admits it as an
  event marked "released by the owner", and workflows run on it. **Recommendation: (2)**, as a consent
  action from the paired browser only: a false positive on an invoice otherwise drops out of every
  follow-up, and the owner's release is the human check the filter asks for.

**Inherited from zoom 6** (this chapter is drafted with the proposed answers): revoke button without
a card, shell tool for personas, secret entry requires a paired browser.

## 10. Checks

| Contract | Proof |
| --- | --- |
| A bearer token can read but never answer a card, write settings or post a secret | each consent route with the bearer: `403 consent_required` |
| A browser mutation without the CSRF header or with a foreign origin is refused | missing header; `Origin` of another host |
| One card, one accepted answer, across surfaces | simultaneous web and Telegram answers; the loser gets `409` or a toast naming the winner |
| An answer to a changed card is refused | edit the draft after rendering; answer with the old hash |
| Expiry is judged at processing time on both surfaces | answer at minute 59 processed at minute 61 |
| The Telegram card message is edited to its final state and loses its buttons | answer on the web, expiry, withdrawal |
| A web-only card is never sent to Telegram | owner edit activation; extension creation |
| An oversized card is still approvable from Telegram, and shows the same short hash as the web | definition with a long diff |
| Only the owner in the configured group is heard; others are dropped and counted | another member, a bot, a private chat, an edited message |
| An update is processed once across a crash | crash after the inbox commit, before and after the reply |
| General and the web share one coordinator conversation; replies go to the triggering surface | message from each surface, then read the web thread |
| An unbound topic gets one fixed reply and no model call | message in a topic without persona; fake model counts calls |
| Quiet hours hold non-urgent messages and release only still-relevant ones | card withdrawn and task closed during the night |
| A recent owner message lets its reply through quiet hours | owner writes at 23:00 |
| Markdown is escaped or converted; a parse failure falls back to plain text once | model text with `<script>`, unbalanced markers |
| A long message is split in order; a failed part stops the rest | 10,000-character reply; fail part 2 |
| A send timeout is never resent and yields one incident | fake Bot API accepting then timing out |
| A missing topic falls back once to General and appears in health | delete the topic on the fake Bot API |
| `429` waits for `retry_after`; pacing stays under 20 per minute | burst of 50 messages |
| A creating mutation retried with its idempotency key creates nothing new | repeat `POST /tasks`; same key, other body: `422` |
| A stale `If-Match` is refused with the current state | two browsers editing the same task or settings |
| The owner cannot move a task to running | `PATCH` state running: `409` |
| The stream replays committed changes only; ephemeral deltas carry no id | roll back a mutation; reconnect mid-reply |
| No secret value appears in any API response, stream entry or audit row | set a secret, scan every response and the audit |
| Secret entry: GET consumes nothing; POST once; a second POST is `410`; short values refused | GET, POST, POST; an 8-character value |
| Settings are all-or-nothing, audited, and restart keys are listed until restart | batch with one invalid key; change the port |
| The offline settings CLI refuses to run while the engine runs and validates like the web | start the engine, run the CLI; invalid zone offline |
| The digest falls back to its template when the model fails, and lists no expired suggestion | failing fake model; suggestion expired overnight |
| Text derived from outside data is labeled with its provenance | task created from a mail: `provenance: external` |
