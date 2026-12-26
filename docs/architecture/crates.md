# Crates: the workspace dependency graph

The graph below is the workspace's own answer: `cargo metadata --format-version 1 --no-deps`
filtered to the in-workspace crates, so it cannot drift from `Cargo.toml`. Regenerate it with:

```bash
cargo metadata --format-version 1 --no-deps --offline \
  | python3 -c 'import json,sys; m=json.load(sys.stdin); \
    [print(p["name"], "->", ", ".join(sorted(d["name"] for d in p["dependencies"] \
      if d["name"].startswith(("withnav","assistant","instinct","bosco"))))) \
    for p in sorted(m["packages"], key=lambda p: p["name"])]'
```

```mermaid
flowchart LR
    withnav["withnav (root)<br>navigator/, server/, app/, nav binary"]
    harness["withnav-harness<br>bus, agent, tools, mcp, permission,<br>memory, secrets, flows, session"]
    sessionhttp["withnav-session-http<br>shared session HTTP bodies + SSE"]
    provider["withnav-provider<br>models, keys, ModelClient, SSE, FIM"]
    clientapi["withnav-client-api<br>wire contract, data only"]
    client["withnav-client<br>HTTP + SSE with Last-Event-ID resume"]
    clientstate["withnav-client-state<br>events to conversation state"]
    tui["withnav-tui<br>ratatui client"]
    instinct["instinct-flow<br>flow engine alone"]
    assistant["assistant (bosco)<br>web routes, personas, telegram, vault"]
    api["assistant-api<br>wire contracts"]
    core["assistant-core<br>pure rules: kanban, N0, guard, displays"]
    engine["assistant-engine<br>SQLite store + migrations, runs, cards"]
    n1["assistant-n1-worker<br>one bounded process per program"]

    withnav --> harness
    withnav --> sessionhttp
    withnav --> tui
    withnav --> client
    withnav --> clientstate
    withnav --> clientapi
    withnav --> provider
    withnav --> instinct
    harness --> provider
    harness --> clientapi
    harness --> clientstate
    harness --> instinct
    sessionhttp --> harness
    sessionhttp --> clientapi
    provider --> clientapi
    provider --> instinct
    client --> clientapi
    clientstate --> clientapi
    tui --> client
    tui --> clientapi
    tui --> clientstate
    assistant --> harness
    assistant --> sessionhttp
    assistant --> clientapi
    assistant --> instinct
    engine --> api
    engine --> core
    core --> api
    n1 --> api
```

Edges point one way; a crate never imports one that depends on it. The pinned invariants live in
`tests/boundaries.rs` (the `withnav-session-http` manifest) and in the `cargo tree -p … -e normal`
checks quoted in `ARCHITECTURE.md`: `withnav-tui` and `withnav-provider` never import the root,
and `withnav-harness` never imports `withnav`, axum or tower-lsp.

Two shapes worth knowing:

- **The wire contract is the bottom.** `withnav-client-api` and `assistant-api` are data only
  (serde types, no tokio/reqwest/ratatui for the former), so a client change never rebuilds a
  server and vice versa.
- **Bosco reuses the middle, not the top.** `assistant` depends on `withnav-harness` and
  `withnav-session-http` but never on the root `withnav`; its own runtime (`assistant-engine`,
  `assistant-core`, `assistant-api`, `assistant-n1-worker`) hangs off `assistant-api` alone.

Sources: `Cargo.toml` (workspace members `crates/*`), `cargo metadata` output above,
`ARCHITECTURE.md` ("Workspace crates"), `tests/boundaries.rs`.
