# Technical specification 7: inputs and APIs

Status: **mostly planned**. Product specification: [bosco-engine.md](../bosco-engine.md) (section 3).
Admission: [execution core](01-execution-core.md), section 3.

## 1. What exists

| Input | Reference |
| --- | --- |
| Clock, finished task, owner's note, call of a workflow | admitted inside the program ([product specification](../bosco-engine.md#31-one-api)) |
| Webhook: `POST /api/v1/events` accepts one signal without data, for one workflow, on the local machine only | [routes](../../../crates/bosco/src/web/routes.rs) |
| HTTP source: the host reads a public JSON address on a schedule | [ADR 0032](../../adr/0032-http-input-sources.md) |

The page's own routes are in [`web/routes.rs`](../../../crates/bosco/src/web/routes.rs). Only conversations have a live
stream.

## 2. Planned: a general input API

The aim is that any script or service can send an event with data. The webhook's route already uses this envelope, with an empty
`payload` and no `evidence`:

```json
{
  "kind": "parcel.delivered@1",
  "id": "dhl-123456-delivered",
  "occurred": "2026-12-03T14:02:00+01:00",
  "payload": { "carrier": "DHL", "tracking": "123456" },
  "evidence": "https://example.invalid/track/123456"
}
```

**Kinds.** The owner approves an event kind on a card: a name, a version and the shape of its data. A source
declares the kinds it may send. The shape of a version never changes; a new version does not replace the old
one, and nothing matches "the latest" implicitly.

**The credential selects the source.** The server sets the trust, the time of receipt and the admission id,
never the sender.

**Services with their own signature** (GitHub, for example) get their own route, whose adapter checks their
protocol and maps the request to this envelope.

## 3. Planned: authentication of sources

Each source has its own credential, which gives the right to send events and nothing else: it is not the
owner's session nor the read-only token. Two forms:

- `Authorization: Bearer <token>`, as the webhook does today;
- a signature: HMAC-SHA-256 with the source's secret over the timestamp header, a dot, and the exact bytes of
  the body, before any parsing. A timestamp more than 300 seconds away from the server's clock, in either
  direction, is refused. A later retry may carry a fresh signature without changing the event.

The credential is checked again in the transaction that admits the event. A request that loses the race with a
revocation admits nothing and learns nothing about earlier events.

## 4. Acknowledgement

The webhook follows these rules today, and the general API must too:

- the identity (source, id) is looked up **before** the kind and the shape are checked, so a retry is still
  recognised after the kind changed;
- the same content returns the first admission; other content is a conflict, recorded for the owner. The
  comparison is made on the canonical JSON of the sender's fields only;
- the answer is sent **after the commit**. A `202` means "stored with its run", not "done";
- a sender in doubt sends the same event again.

## 5. Planned: following changes on the page

Tasks, cards and runs are read again by the page. A stream of changes is planned:

- a journal written **in the same transaction** as the state it describes. A row holds a type, an id and a
  sequence number, never a copy of the content; each change is rendered from the current state when it is
  sent;
- a list answers with the highest sequence it saw; the page opens the stream from there, and keeps the highest
  revision of each item;
- a page too far behind is told to load everything again.

`change_log` has a first shape, used for settings, rights and the owner's actions on workflows; its final one is settled with this stream.
Creating routes should then accept an `Idempotency-Key`, so that a repeated request creates nothing twice.
