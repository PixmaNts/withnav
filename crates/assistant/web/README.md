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
npm run build      # typecheck, then dist/
npm run build:embed  # the dist/ committed for the assistant binary to embed: same, with the development bar
npm run typecheck
npm test           # vitest
```

## Where things are

| Path | What |
| --- | --- |
| `src/api/types.ts` | The data contract: every shape the screens read and write |
| `src/api/client.ts` | `AssistantApi`, the single seam between the screens and the assistant |
| `src/api/queries.ts` | TanStack Query hooks; screens only use these |
| `src/api/mock/` | In-memory `AssistantApi` over the demo household, with outside events and the Demo / Worst case / Empty data |
| `src/theme/` | WithNav theme families → shadcn variables (Moss Light by default) |
| `src/components/` | Shell, decision card, chips, persona marks, motion helpers |
| `src/screens/` | One file per screen; the Studio is loaded on demand |

## Replacing the mock with the real API

Implement `AssistantApi` over HTTP in `src/api/` and export it from `client.ts` instead of
`createMockApi()`. No screen changes: they go through `queries.ts`. What the implementation must
keep (the mock's tests in `src/api/mock/server.test.ts` pin each rule):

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

`dev` (simulated outside events, data switch) is optional and absent from the real API; the
development bar only renders when it exists and the build is a dev build (or `VITE_DEVTOOLS=1`).

## The committed `dist/`

`dist/` is committed, like `webui/dist`, so the `assistant` binary can embed it with
`include_dir!` without a Node toolchain. Until the HTTP API exists the app runs on the mock, so the
committed build keeps the development bar (`npm run build:embed`) to make it usable as a demo.
Rebuild it with `npm run build:embed` and commit it with the change; switch to `npm run build` once
`client.ts` talks to the real API.
