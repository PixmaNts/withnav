# Overview: what runs and who talks to whom

Sources: `src/app.rs`, `src/app/`, `src/server/`, `crates/assistant/src/` (`web/`, `telegram.rs`,
`persona_mcp.rs`, `acp/`, `n1.rs`), `crates/assistant/Cargo.toml`.

```mermaid
flowchart TB
    subgraph clients["Clients of nav serve"]
        ext["vscode-withnav (TypeScript)<br>LSP through the nav lsp bridge, HTTP+SSE"]
        tui["nav tui — crates/withnav-tui<br>HTTP+SSE"]
        web["nav web, in a browser — webui/<br>pairing code, then browser credential"]
        acp["nav acp — src/app/acp/<br>ACP v1 over stdio"]
        run["nav run — src/app/run.rs<br>one task, then exit"]
    end

    subgraph navserve["nav serve — the owner of nav's withnav.db (ADR 0041)"]
        nav["src/navigator/ — Language Server, layers, editor flows"]
        srv["src/server/ — HTTP/SSE routes, pairing, embedded webui"]
    end

    subgraph bosco["bosco serve — the personal assistant (crates/assistant)"]
        bweb["web/ — /api/v1 routes, personas, conversations, admin, backup"]
        beng["assistant-engine — SQLite store, events, runs, board, cards"]
        bn1["bosco-n1-worker — one bounded process per small program"]
        bweb --> beng
        bweb --> bn1
    end

    subgraph shared["Shared crates, linked into both programs"]
        harness["withnav-harness<br>bus, agent loop, tools, MCP, permission, memory, sessions"]
        prov["withnav-provider<br>model catalogue, keys, ModelClient, SSE"]
        harness --> prov
    end

    bpage["Bosco's page, in a browser<br>crates/assistant/web"]
    models["Model providers"]
    mcps["MCP servers (stdio / Streamable HTTP)"]
    tg["Telegram bot API"]
    outside["Outside agents (ACP, one process each)"]

    ext --> nav
    ext --> srv
    tui --> srv
    web --> srv
    acp --> srv
    run --> srv
    nav --> harness
    srv --> harness
    bweb --> harness
    bpage --> bweb
    prov --> models
    harness --> mcps
    bweb --> tg
    bweb --> outside
```

Reading of the diagram:

- `nav serve` is the single process that owns `withnav.db`; the first client starts it in the
  background, and the LSP and HTTP channels meet inside it (one LSP connection per editor).
- Bosco is a second program on the same harness, not a client of `nav serve`: its web host starts
  one session service per conversational persona (`Service::with_composition`), with its own
  directories and no editor.
- The terminal client is split into four crates so a change to it does not rebuild the server:
  `withnav-tui` → `withnav-client` (HTTP+SSE) → `withnav-client-api` (wire contract) and
  `withnav-client-state` (events → conversation state).
- The owner token never reaches a URL, a browser or argv: `nav web` trades a single-use pairing
  code (60 s) at `POST /v1/pair/exchange` for a 12 h browser credential kept in `sessionStorage`;
  the middleware accepts that credential wherever the owner token is accepted except the
  owner-only routes (`/v1/shutdown`, `/v1/pair`, `/v1/lsp`) — `src/server/pairing.rs`,
  `src/app/web.rs`.

This page maps processes, not routes: see `src/server/routes.rs` and `crates/assistant/src/web/`.
