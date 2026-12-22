# Technical specification 7: inputs and APIs

Status: **mostly not built**. Written 2026-12-03 as a design; checked against the code of release 0.11.0
on 2026-12-22. Product specification: [assistant-engine.md](../assistant-engine.md)
(section 3). Admission: [zoom 1](01-execution-core.md) section 3. Settled with the owner in the
technical grill of 2026-12-03.

**As built, in short.** Two inputs from outside exist, and neither is the general API designed here:

- the **webhook wake**: `POST /api/v1/events` accepts one data-free signal for one workflow per home;
- **HTTP sources**: the host reads a public JSON address on a schedule
  ([ADR 0032](../../adr/0032-http-input-sources.md)).

The clock, a finished task, the owner's note and calls of workflows are admitted in-process. The mail
connector was removed on 2026-12-22. The contract of every route is the
[HTTP API](../../../crates/assistant/API.md).

## 1. Input API

**As built.** The route takes the envelope below with fixed values: `kind` is `webhook.wake@1`, `payload` is
empty, and `evidence` is refused. It is served on a loopback listener without a public origin; elsewhere
it answers `404`. There is no OpenAPI document and no provider-specific webhook. The general form is
planned.

- **HTTP + JSON**, versioned path: `POST /api/v1/events`. Scripts and services that can emit
  this envelope call it directly. Generate its OpenAPI document from the code.
- **Provider webhooks** with their own wire format or signing protocol use a provider-specific
  endpoint. Its adapter authenticates the raw request according to that provider's protocol,
  then maps it to the common envelope with a stable provider event ID. The common endpoint
  does not accept arbitrary provider payloads or signature schemes.
- **Internal sources** (mail polling, clock, kanban, extensions run by the engine) call the same
  admission function in-process, not HTTP.

Request body:

```json
{
  "kind": "parcel.delivered@1",
  "id": "dhl-123456-delivered",
  "occurred": "2026-12-03T14:02:00+01:00",
  "payload": { "carrier": "DHL", "tracking": "123456" },
  "evidence": "https://example.invalid/track/123456"
}
```

The credential selects the source; the server assigns trust, receipt time and admission ID.
Reject unknown envelope fields, duplicate JSON object keys and malformed envelopes. `occurred`
is an RFC 3339 event time, not the signature timestamp.

## 2. Event kinds

**As built.** Event kinds are versioned definitions, installed by the engine for its own inputs and by the
approval of an HTTP source (`source.<id>@1`). The owner cannot declare other kinds yet. A source's event
shape cannot change: every version keeps `@1`.

- A kind is a **definition** like the others ([zoom 3](03-definitions.md)): a namespaced name with a version
  (`parcel.delivered@1`) and its JSON Schema. Created with the coordinator, approved by a card.
- A source declares the kinds it may emit. A new event of an unknown kind, of a kind the source
  did not declare, or not matching its schema is refused. Authenticated retries of committed
  events are resolved before current kind and schema checks (section 4).
- The approved schema is immutable for that kind version. A new version (`@2`) does not replace
  `@1`; source allowlists and workflow subscriptions name each exact version they accept. No
  implicit latest-version match. Internal sources use the same versioned identity.

## 3. Authentication of sources

**As built.** One bearer token, 256 bits, for the one webhook source. The engine keeps its SHA-256 only. A
replacement moves to the next generation and needs a new approval. HMAC signatures and several
credentials are planned.

Each external source has its own credential in the vault, bound to its source ID. Source
credentials grant only event submission and confer **external** trust; they are not owner
credentials. The owner session and engine owner bearer token do not authenticate a source.

For `POST /api/v1/events`, configure either `Authorization: Bearer <token>` or the following
HMAC protocol for the source:

- `X-Source-Key-Id` selects the credential; `X-Event-Timestamp` is canonical decimal Unix seconds
  (ASCII digits, no leading zero except `0`); `X-Event-Signature` is `v1=` followed by 64 lowercase
  hex digits. Reject duplicate authentication headers and ambiguous credentials.
- Compute HMAC-SHA-256 with that credential's secret over the ASCII timestamp as received,
  one ASCII `.` byte, and the exact HTTP body bytes before JSON parsing. The endpoint accepts
  no content encoding. Compare the decoded MAC in constant time.
- Reject timestamps more than 300 seconds before **or after** server time. A later retry can
  carry a fresh timestamp and signature without changing the event. Provider-specific routes
  instead document and enforce their own signature and replay rules.

Recheck the credential's active version, source binding and applicable request freshness in the
admission writer transaction, serialized with revocation and rotation. An attempt that loses
the race to revocation cannot admit an event or retrieve a duplicate acknowledgement.

## 4. Acknowledgement

**As built.** In service for the webhook: once per id, conflict on other content, answer after the commit. A
workflow the owner retired, or a source not approved yet, answers `401`. The status codes are in the
[HTTP API](../../../crates/assistant/API.md).

After authentication and envelope parsing, look up `(source, id)` in the admission transaction.
Compare a SHA-256 digest of the RFC 8785 canonical JSON of the sender fields (`id`, `kind`,
`occurred`, `payload`, and `evidence` when present). Omission is distinct from explicit null;
timestamp strings are compared as sent, not converted between time zones. Exclude credentials,
signature headers, receipt time, trust and all other server metadata. For a provider adapter,
hash its mapped envelope, not the provider's raw request. Keep the digest with the admission
identity for as long as that key is deduplicated.

Only a new key goes through current kind allowlist and schema validation and can create runs.
An existing key returns the original admission ID for the same digest or records a conflict
for a different digest, even if the current kind definition changed.

| Situation | Response |
| --- | --- |
| Admitted (committed) | `202 Accepted`, with the event's admission id |
| Same id, same content (a retry) | `202 Accepted`, same admission id, nothing created |
| Same id, different content | `409 Conflict`, conflict recorded for the owner |
| Malformed JSON or envelope | `400 Bad Request` |
| Request exceeds the body limit | `413 Content Too Large` |
| Unsupported media type or content encoding | `415 Unsupported Media Type` |
| Unknown or undeclared kind, schema mismatch | `422 Unprocessable Content`, with the validation errors |
| Missing, bad or revoked credential, bad signature, outside the replay window | `401 Unauthorized` |
| Below the disk-space floor ([zoom 2](02-data-and-storage.md)) or writer temporarily unavailable | `503 Service Unavailable` with `Retry-After` |

Results that depend on the admission transaction are sent **only after commit**. No `202` or
`409` is sent if the required transaction fails. Retry an uncertain outcome with the same sender
fields and ID, while the key remains in the deduplication horizon and the credential is valid.

## 5. Mail through the Thunderbird connector

**Abandoned.** The connector, its filter and its list of rejected mails were removed on 2026-12-22: mail is an
ordinary use of workflows and of the MCP servers granted to personas. A workflow reads a mailbox on a
schedule, through an MCP tool. The text below is the design of 2026-12-03.

- **Polling every 2 minutes** per account, configurable.
- The connector **re-reads the Thunderbird connection file at each cycle**: its port and token change
  at each Thunderbird start. It speaks the extension's HTTP JSON-RPC directly (no Node runtime is
  needed on the host).
- Validate connection-file ownership and permissions and require the expected local HTTP
  JSON-RPC endpoint: a literal loopback address, valid port and fixed RPC path. Never use proxies,
  follow redirects or fall back to stale discovery data. On discovery failure, do not send the token.
- List and count the same account, folders and overlap window. Reconcile distinct listed keys
  against the count. Reuse committed dispositions for known keys without refetching bodies.
- For unknown keys, filter locally and extract permitted fields from clean mail before admission,
  outside the writer transaction. Never persist raw bodies or attachments in storage, reviews,
  logs or model traces.
- Later: contribute an incremental "messages since key X" tool to the extension.

| Terminal disposition | Committed result |
| --- | --- |
| Clean | Validated event with extracted fields and mail reference, and its runs |
| Rejected | Reference, sanitized reason and limited header preview for review or dismissal only; no event or run |
| Unreadable | Same review fields where available; no event or run |

Count each listed key once, including known keys and all three dispositions. Commit dispositions,
events/runs, cursor, reconciliation state and successful health checkpoint together per account
batch. Failed discovery, incomplete enumeration, count mismatch, transient fetch or extraction
failure, or filter outage means **couldn't check**: preserve the last success and leave the batch
and cursor uncommitted. A filter outage is not a terminal disposition. Surface definitive
unreadable items separately, not as "nothing new".

Coverage is **best effort**, not lossless: overlap and counts catch some gaps, but Thunderbird's
listing is not a stable mailbox snapshot. Messages can disappear or arrive outside the window.

```mermaid
sequenceDiagram
    participant C as Mail connector (every 2 min)
    participant F as Connection file
    participant T as Thunderbird extension
    participant D as Local processing
    participant A as Admission writer

    C->>F: read fresh descriptor
    C->>C: validate expected loopback endpoint
    opt valid endpoint
        C->>T: list and count in the same scope
        T-->>C: count and keys
        C->>T: fetch unknown keys only
        T-->>C: messages or read failures
        C->>D: filter readable mail and extract clean fields
        D-->>C: clean fields, rejection or failure
        C->>C: reconcile known and new dispositions
    end
    opt complete and reconciled
        C->>A: atomically write dispositions, events/runs, cursor, reconciliation and health
        A-->>C: commit result
    end
    opt any check or commit failed
        C->>A: report couldn't check without advancing cursor
    end
```

## 6. Web app API

**As built.** HTTP and JSON are in service. Only conversations have a live stream; tasks, cards and runs are
read again by the page. The change stream and the generated TypeScript types are planned.

- **HTTP + JSON** for requests and **SSE** for live updates (kanban, cards, runs, source health).
  Append changes durably in the same transaction as the state they describe. Publish only
  committed changes in change-sequence order. SSE IDs encode stream identity and change
  sequence, not admission sequence; heartbeats carry no ID.
- Return a watermark from the same read snapshot as the initial state. Open the stream after
  that watermark; on reconnect use `Last-Event-ID`. Replay retained changes strictly after the
  cursor, then continue live without a gap. The client ignores already-applied IDs. If a cursor
  is expired, invalid, ahead of the stream or from a replaced stream, signal `resync_required`
  without an ID and close. Replace client state with a fresh snapshot and reconnect. A client
  falling behind retention uses the same resync path.
- Generate **TypeScript types from explicit Rust request, response and SSE DTOs** and check
  generated artifacts in CI. This is a migration target, not a property of the current
  `Json<Value>` handlers. Dynamic event payloads remain runtime-validated against kind schemas.
- Reads and SSE accept a paired browser cookie or the read-only bearer; browser mutations
  require pairing and CSRF protection. Source admission uses separate credentials (zoom 10).

## 7. Checks

This is what the design wanted proven, not a list of existing tests. The rows on mail, HMAC, the change
stream and generated types have no code to test.

| Contract | Proof |
| --- | --- |
| An answer is sent only after the commit; a retry creates nothing | kill the server before / after commit, retry |
| Each row of the acknowledgement table returns its code | one request per row |
| A source cannot emit a kind it did not declare | undeclared kind |
| A replayed signed webhook outside the window is refused | old timestamp, valid signature |
| A revoked credential is refused at once | revoke then send |
| The mail connector survives a Thunderbird restart (new port and token) | restart the fake extension between cycles |
| Discovery fails closed | wrong endpoint or redirect; verify no token is forwarded |
| Reconciliation counts all terminal outcomes without refetching known keys | mix clean, rejected, unreadable and known keys |
| Mail checkpoint and dispositions are atomic | crash before and after commit; inspect cursor, reconciliation state and runs |
| Doubt reports "couldn't check" without advancing | fake extension down; count mismatch; transient fetch or filter failure |
| Authenticated retries precede schema changes and respect revocation | change schema, retry; pause after authentication, revoke, resume |
| HMAC covers exact bytes and rejects future skew | alter whitespace without resigning; sign a future timestamp outside the window |
| SSE replays only committed changes or requests resync | roll back a mutation; reconnect across commits; expire the cursor |
| Generated TypeScript matches Rust wire DTOs | regenerate in CI and fail on diff; check actual serialized response and SSE shapes |

## 8. Related contracts

**Historical**, 2026-12-03.

- [Execution core](01-execution-core.md) owns admission order and the caller-owned writer
  transaction. Internal callers receive `admitted`, `duplicate`, `conflict` or `invalid` per
  event. A successful [extension poll](08-n2-extensions.md#7-sources) commits `admitted`,
  `duplicate` and `conflict` outcomes with staged KV writes, the new cursor and `checked` health.
  Any `invalid` event rolls back the entire batch, including earlier admissions: no staged KV
  writes or cursor advance, and no new successful health checkpoint. Report `couldn't check`
  separately, preserving the last success.
- [Storage](02-data-and-storage.md) retains admission identity and digest, mail dispositions
  and reconciliation, and the committed surface change log.
- [Definitions](03-definitions.md) simulate extracted fields only; raw mail is neither stored
  nor replayed. [Surfaces](10-surfaces.md) owns review/dismissal and the SSE wire contract.
- [Rights](06-rights-guard-secrets.md) separates source credentials from owner credentials.
  The writer serializes the authorization recheck with revocation before deduplication.
- [Software architecture](09-software-architecture.md) places wire DTOs in `assistant-api`;
  generating TypeScript and OpenAPI and checking drift in CI are migration contracts.
