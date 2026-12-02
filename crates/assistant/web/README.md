# Assistant web app

The personal assistant's web UI: Today, Work and its detail, Workflows and the Studio, Team and
channels, Ask. Design and decisions: `docs/design/ASSISTANT.md`; the visual reference is
`docs/design/Personal Assistant.dc.html`.

Stack: React + TypeScript on Vite, Tailwind CSS v4, shadcn/ui in its Base UI flavour (copied into
`src/components/ui/`, icons swapped to Phosphor), TanStack Query, motion, NumberFlow, Sonner,
`@xyflow/react` for the decision-flow graph.

## Commands

```sh
npm ci
npm run dev        # http://localhost:5183, mock data and the development bar
npm run dev:server # the same page on a local `assistant serve` (proxied /v1, ASSISTANT_URL overrides 127.0.0.1:8711)
npm run build      # typecheck, then dist/: the real API, no mock data, no development bar
npm run typecheck
npm test           # vitest
```

## Where things are

| Path | What |
| --- | --- |
| `src/api/types.ts` | The data contract: every shape the screens read and write |
| `src/api/client.ts` | `AssistantApi`, the single seam between the screens and the assistant, its `features` and `session` |
| `src/api/http.ts` | `AssistantApi` over the server (`../API.md`): maps its domain records to `types.ts` |
| `src/api/wire.ts`, `src/api/events.ts` | The server's JSON, and the event stream (fetch streaming, `Last-Event-ID` resume) |
| `src/components/SessionGate.tsx` | Pairing: reads `#pair=<code>` once, exchanges it for the session cookie, or asks for a code |
| `src/api/queries.ts` | TanStack Query hooks; screens only use these |
| `src/api/mock/` | In-memory `AssistantApi` over the demo household, with outside events and the Demo / Worst case / Empty data |
| `src/theme/` | WithNav theme families → shadcn variables (Moss Light by default) |
| `src/components/` | Shell, decision card, chips, persona marks, motion helpers |
| `src/screens/` | One file per screen; the Studio is loaded on demand |

## The real API and the mock

`client.ts` picks the implementation at build time (`__ASSISTANT_MOCK__`, see `vite.config.ts`):
`npm run dev` and the tests use the mock, `npm run build` and `npm run dev:server` use
`http.ts`. A production bundle does not contain the mock or the development bar.

The browser signs in by pairing (`assistant pair` prints a `/#pair=<code>` link, see `../API.md`):
the session is an HttpOnly cookie the page never reads; nothing is kept in `localStorage`. Every
write sends `X-Assistant-Request: 1`. A `401` anywhere shows the pairing screen again.

`http.ts` maps the server's lean records: milliseconds become ISO times, `answered_via` and
`answered_at` become `answer.via` and `answer.at`, source `unchecked` becomes `couldnt_check`,
decision `evidence_refs` resolve to the evidence labels of the item. An open item whose next move
is the owner's and that has no pending question is shown as one "your move" card that completes
it (`paid` for a bill); undo uses the server's ten-second token, kept in the tab. The clock and
time zone are the browser's. Live updates: each event kind refetches only the queries it touches
(`affectedRoots` in `queries.ts`).

`features` marks what the server does not serve yet; those parts show a "Not connected yet"
note instead of invented data: Ask (`ask`), changing a workflow with the Coordinator
(`workflowEdit`) and the Telegram routing history and conversations (`channels`). Source repair
buttons, decision graphs and taking back an answered question are also absent.

What any implementation must keep (the mock's tests in `src/api/mock/server.test.ts` pin each
rule, `src/api/http.test.ts` the adapter):
- A decision is one record. The first valid answer, from any surface, sets `answer` (`via`,
  `at`) and `outcome`; a later answer returns the record unchanged. A moot decision is
  `withdrawn` with its reason, never left open.
- Items close by their own condition; late evidence attaches to a done item without reopening it.
- Suggestions carry `expires_at`; expiry is silent and leaves the parent watch active.
- Sources report `state` (`ok` or `couldnt_check`) with `last_ok_at`; never an empty result for a
  source that could not be checked.
- A workflow edit with a non-empty `permission_delta` activates only with `grant: true`.
- `subscribe(listener)` fires on every change, whoever made it (the server's event stream), so an
  answer given in Telegram shows on the web without a reload.
- Times are ISO 8601 with an offset; the UI formats them in `Clock.time_zone`.

`dev` (simulated outside events, data switch) exists on the mock only, and so does the
development bar.

## The committed `dist/`

`dist/` is committed, like `webui/dist`, so the `assistant` binary can embed it with
`include_dir!` without a Node toolchain. Rebuild it with `npm run build` and commit it with the
change.
