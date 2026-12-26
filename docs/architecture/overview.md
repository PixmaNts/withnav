# Overview: what runs and who talks to whom

Sources: `ARCHITECTURE.md` ("What runs"), `src/app.rs`, `src/app/serve.rs`, `crates/assistant/src/lib.rs`.

```mermaid
flowchart TB
    subgraph clients["Clients of nav serve"]
        ext["vscode-withnav (TypeScript)<br>LSP over stdio, HTTP+SSE with the owner token"]
        tui["nav tui — crates/withnav-tui<br>HTTP+SSE"]
        web["nav web / browser — webui/<br>pairing code, then browser credential"]
        acp["nav acp — src/app/acp/<br>ACP v1 over stdio"]
        run["nav run — src/app/run.rs<br>one task, exit 3 on permission, 130 on interrupt"]
    end

    subgraph navserve["nav serve — the one owner of withnav.db (ADR 0041)"]
        nav["src/navigator/ — Language Server, layers, editor flows, replay, log"]
        srv["src/server/ — HTTP/SSE routes, pairing, embedded webui"]
        harness["crates/withnav-harness/ re-exported at the root paths<br>bus sequencer+runtime, agent loop, tools, MCP,<br>permission, memory, secrets, flows, session store"]
        prov["crates/withnav-provider/ — models catalogue, keys, one ModelClient per endpoint, chat SSE, FIM, System One"]
        nav --> srv --> harness --> prov
    end

    subgraph bosco["bosco — the personal assistant (crates/assistant)"]
        bweb["web/ — /api/v1 routes over assistant-engine<br>personas, conversations, Telegram, admin, vault, backup"]
        beng["crates/assistant-engine — SQLite store + migrations,<br>event admission, workflow runs, kanban, cards"]
        bcore["crates/assistant-core + assistant-api — pure rules, wire contracts"]
        bn1["crates/assistant-n1-worker — one bounded process per small program"]
        bweb --> beng --> bcore
        beng --> bn1
        bweb -. runs on .-> harness
    end

    ext --> navserve
    tui --> srv
    web --> srv
    acp --> srv
    run --> srv

    models["Model providers (OpenAI-compatible chat SSE, FIM, System One)"]
    mcps["MCP servers (stdio / Streamable HTTP)"]
    tg["Telegram bot API"]
    prov --> models
    harness --> mcps
    bweb --> tg
```

Reading of the diagram:

- `nav serve` is the single process that owns `withnav.db`; the first client starts it in the
  background, and the LSP and HTTP channels meet inside it (one LSP connection per editor).
- Bosco is a second product on the same harness: its web host composes sessions through
  `Service::with_composition` with its own `HostComposition`, its own directories, no editor.
- The terminal client is split into four crates so a change to it does not rebuild the server:
  `withnav-tui` → `withnav-client` (HTTP+SSE) → `withnav-client-api` (wire contract) and
  `withnav-client-state` (events → conversation state).
- The owner token never reaches a URL, a browser or argv: `nav web` trades a single-use pairing
  code (60 s) at `POST /v1/pair/exchange` for a 12 h browser credential kept in `sessionStorage`;
  the middleware accepts that credential wherever the owner token is accepted except the
  owner-only routes (`/v1/shutdown`, `/v1/pair`, `/v1/lsp`) — `src/server/pairing.rs`,
  `src/app/web.rs`.

Uncertainty: the exact set of routes each client class calls is spread over
`src/server/routes.rs` and `crates/assistant/src/web/`; this page maps processes, not routes.
