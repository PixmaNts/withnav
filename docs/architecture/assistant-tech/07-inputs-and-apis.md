# Technical specification 7: inputs and APIs

Status: **Proposed**, 2026-12-03. Product specification: [assistant-engine.md](../assistant-engine.md)
(section 3). Admission: [zoom 1](01-execution-core.md) section 3. Settled with the owner in the
technical grill of 2026-12-03.

## 1. Input API

- **HTTP + JSON**, versioned path: `POST /api/v1/events`. Any tool can call it (curl, a script, Home
  Assistant, a provider's webhook). Described by an OpenAPI document generated from the code.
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

The source is not in the body: it comes from the credential (section 3), and so does the trust
level.

## 2. Event kinds

- A kind is a **definition** like the others (zoom 3): a namespaced name with a version
  (`parcel.delivered@1`) and its JSON Schema. Created with the coordinator, approved by a card.
- A source declares the kinds it may emit. An event of an unknown kind, of a kind the source did
  not declare, or not matching its schema is refused.
- A new version of a kind (`@2`) is a new kind; subscriptions name the versions they accept.

## 3. Authentication of sources

- Each source has **its own credential** in the vault:
  - a **bearer token** for scripts;
  - an **HMAC signature** for services that sign their webhooks, with a timestamp header and a
    replay window (e.g. 5 minutes), on top of the event id deduplication.
- Trust is **external** for every source registered this way.
- Revoking a source's credential cuts it immediately.

## 4. Acknowledgement

| Situation | Response |
| --- | --- |
| Admitted (committed) | `202 Accepted`, with the event's admission id |
| Same id, same content (a retry) | `202 Accepted`, same admission id, nothing created |
| Same id, different content | `409 Conflict`, conflict recorded for the owner |
| Unknown or undeclared kind, schema mismatch | `422 Unprocessable Content`, with the validation errors |
| Bad or revoked credential, bad signature, outside the replay window | `401 Unauthorized` |
| Below the disk-space floor (zoom 2) | `503 Service Unavailable` with `Retry-After` |

The answer is sent **only after the commit**, so a sender may always retry safely.

## 5. Mail through the Thunderbird connector

- **Polling every 2 minutes** per account, configurable.
- The connector **re-reads the Thunderbird connection file at each cycle**: its port and token change
  at each Thunderbird start. It speaks the extension's HTTP JSON-RPC directly (no Node runtime is
  needed on the host).
- It keeps the existing safety logic: an overlap window, deduplication by message key, count
  reconciliation, and "couldn't check" on any doubt. Each account has its own health.
- Only extracted fields and the mail reference are stored (zoom 2); the mail goes through the
  injection filter before admission (product spec 3.4).
- Later: contribute an incremental "messages since key X" tool to the extension.

```mermaid
sequenceDiagram
    participant C as Mail connector (every 2 min)
    participant F as Connection file
    participant T as Thunderbird extension
    participant D as Injection filter
    participant A as Admission

    C->>F: read port and token
    C->>T: list messages in the overlap window
    T-->>C: message keys and headers
    C->>C: dedupe, reconcile counts
    alt cannot reconcile or unreachable
        C->>A: source health: couldn't check
    else ok
        C->>T: fetch new messages
        C->>D: decide: injection?
        D-->>C: clean / suspect
        C->>A: admit clean events (extracted fields + reference), c‍ursor advanced
        C->>A: record suspects for review
    end
```

## 6. Web app API

- **HTTP + JSON** for requests, **server-sent events (SSE)** for live updates (kanban, cards, runs,
  source health), as today.
- **TypeScript types are generated from the Rust types**, so the web app and the engine cannot
  drift.
- Same authentication as today: paired browser session cookie and CSRF header (zoom 6, section 4).

## 7. Checks

| Contract | Proof |
| --- | --- |
| An answer is sent only after the commit; a retry creates nothing | kill the server before / after commit, retry |
| Each row of the acknowledgement table returns its code | one request per row |
| A source cannot emit a kind it did not declare | undeclared kind |
| A replayed signed webhook outside the window is refused | old timestamp, valid signature |
| A revoked credential is refused at once | revoke then send |
| The mail connector survives a Thunderbird restart (new port and token) | restart the fake extension between cycles |
| An unreachable or inconsistent mailbox reports "couldn't check", never "nothing new" | fake extension down; count mismatch |
| The generated TypeScript types match the server's | build check |
