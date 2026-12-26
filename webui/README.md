# WithNav WebUI

For the Studio's inputs, nodes, testing and reload, see the [InstinctFlow Captain's guide](../docs/instinct-flow.md).

A browser client of the WithNav session server: the same HTTP/SSE API the terminal client and the
VS Code extension use (`src/server/routes.rs`). Vite + React + TypeScript, plain CSS with eight
themes (`src/theme/themes.ts`). Fonts and icons are bundled; nothing loads from a CDN.

## Develop

```sh
# 1. A scratch server, so the real history stays untouched (port 7311 is what Vite proxies to):
XDG_DATA_HOME=/tmp/opencode/withnav-webui-data nav serve --port 7311

# 2. The app, with hot reload, on http://localhost:5173
cd webui
npm install
npm run dev
```

- The server always wants its token. It writes it to
  `/tmp/opencode/withnav-webui-data/withnav/server/owner.json`; pass it as `WITHNAV_TOKEN`:
  `WITHNAV_TOKEN=$(jq -r .token <that file>) npm run dev`. The dev server adds it as
  `Authorization: Bearer` to the `/v1` calls of its own page, never to another site's. Dev only:
  it never reaches the built app.
- The server answers only its own address, so the proxy in `vite.config.ts` rewrites `Host` and
  `Origin`: every page works in development against a real server.
- `WITHNAV_SERVER` changes the proxied server (default `http://127.0.0.1:7311`).
- `/v1/*` is proxied as is, event streams included.
- The Studio (`#/studio?ws=…&flow=…&loc=…`) opens a project that has a conversation: the server refuses
  the flows of any other folder. Start one in the chat first.
- In production `nav web` opens `http://127.0.0.1:<port>/#pair=<code>`: the app trades the single-use
  code (`POST /v1/pair/exchange`) for an expiring browser credential, keeps it in `sessionStorage`
  for that tab, removes the code from the address bar and sends the credential as
  `Authorization: Bearer` on every `/v1` call. A 401 shows "Session expired".

## Check

```sh
npm test            # vitest: SSE decoder, transcript projection (with recorded streams), compose routing, settings logic, studio graph logic
npx tsc --noEmit    # strict type check
npm run build       # type check + production build into webui/dist/
```

## Build and commit `dist/`

The server serves `webui/dist/` as it is in the repository, so **after any change under `webui/`,
run `npm run build` and commit the new `dist/` with it.** Asset paths are absolute from `/`
(`base: "/"`), and routes live in the URL hash (`#/chat?ws=…&s=…`), so the server only needs to
answer `/` with `index.html` and `/assets/*` with the files.

## Layout

| Path | What it holds |
| --- | --- |
| `src/api/` | HTTP client with the bearer token, SSE reader (`fetch` + stream, `Last-Event-ID` resume, backoff, `resync`), TanStack Query hooks |
| `src/session/` | The event reducer: one projection for history replay and live events; tool-row text, wake parsing, command outcomes |
| `src/components/` | Shell pieces: sidebar, transcript, composer, model picker, command palette, right panel, subagent view |
| `src/settings/` | The Settings page (`#/settings?ws=…&section=…`): sections, catalogue picker, immediate saves |
| `src/memory/`, `src/projects/` | The memory register (`#/memory`) and the projects and groups page (`#/projects`) |
| `src/lib/settings.ts` | Settings field mapping, sidebar summaries, search, the save state (tested) |
| `src/lib/catalog.ts` | Catalogue grouping gateway › provider, shared by the model picker and Settings |
| `src/theme/` | Theme tokens (CSS custom properties) and the local theme choice; `tui.theme` from config.json wins |
| `src/studio/` | The InstinctFlow Studio (`#/studio`), loaded on demand: React Flow canvas derived from the flow definition (`graph.ts`, `canvasModel.ts`, tested), inspector, run bar, typed flows API client (`api.ts`). Imports nothing from the chat pages |
| `src/router.ts` | Hash routes: `chat`, `settings`, `studio`, `memory`, `projects` |
