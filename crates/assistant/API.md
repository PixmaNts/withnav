# Assistant HTTP API

`assistant serve` runs the engine host: it owns `data/engine.db` (tasks, cards, workflows, runs)
and serves the web app and the owner's API under `/api/v1/`. Browser credentials live apart in
`data/browser.db`. The proof-of-concept `/v1/` API and its `work.db` are gone: the engine
replaces them.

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
