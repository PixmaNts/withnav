# Crates: the workspace dependency graph

The graph below is the workspace's own answer: `cargo metadata --format-version 1 --no-deps`
filtered to the in-workspace crates, so it cannot drift from `Cargo.toml`. Regenerate it with:

```bash
cargo metadata --format-version 1 --no-deps --offline \
  | python3 -c 'import json,sys; m=json.load(sys.stdin); names={p["name"] for p in m["packages"]}
for p in sorted(m["packages"], key=lambda p: p["name"]):
    print(p["name"], "->", ", ".join(sorted(d["name"] for d in p["dependencies"] if d["name"] in names and d["kind"] is None)))'
```

Dev-dependencies are left out.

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
    core["assistant-core<br>pure rules: kanban, N0, displays"]
    engine["assistant-engine<br>SQLite store and its schema, runs, cards"]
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
    assistant --> api
    assistant --> core
    assistant --> engine
    assistant --> n1
    engine --> api
    engine --> core
    core --> api
    n1 --> api
```

Edges point one way; a crate never imports one that depends on it. `withnav-tui` and
`withnav-provider` never import the root, and `withnav-harness` never imports `withnav`, axum or
tower-lsp (check with `cargo tree -p <crate> -e normal`). The `withnav-session-http` manifest is
pinned by `crates/withnav-session-http/tests/boundaries.rs`.

Two shapes worth knowing:

- **Wire contracts sit at the bottom.** `withnav-client-api` and `assistant-api` depend on no crate
  of the workspace.
- **Bosco reuses the harness, not the root.** `assistant` never depends on `withnav`; it adds its
  own `assistant-engine`, `assistant-core`, `assistant-api` and `assistant-n1-worker`.

## What each crate owns

| Crate | Owns | Depends on (normal dependencies) |
| --- | --- | --- |
| `withnav-client-api` | the wire contract: the event envelope and every payload (`event.rs`), the HTTP request and response bodies (`protocol.rs`), the settings bodies (`settings.rs`), the session ledger and its bounds (`ledger.rs`), the session goal, its bounds, its two event payloads and `GoalLog`, the fold of its events (`goal.rs`), and the value types they refer to (`provider.rs`, `tools.rs`, `permissions.rs`, `command.rs`). Data only. | `serde`, `serde_json`, `ulid`, `time`, `thiserror`; no tokio, no reqwest, no ratatui |
| `withnav-client` | the Rust HTTP client of the session server (`client.rs`) and the SSE subscription with reconnect and `Last-Event-ID` resume (`stream.rs`, which yields its own `StreamEvent` and ends the subscription on a frame past `MAX_FRAME_BYTES`, 4 MiB, counted since the last blank line) | `withnav-client-api`, `reqwest`, `tokio`, `sse-stream` |
| `withnav-client-state` | what a client keeps of one conversation, rebuilt from the events: blocks, activity, the model selection, child agents, pending requests (`apply_envelope`, `SessionState`); no I/O, no terminal | `withnav-client-api`; no tokio, no reqwest, no ratatui |
| `withnav-tui` | the ratatui client: input and editor, reducer, views, themes, the settings screen, the runtime loop and the effects | `withnav-client`, `withnav-client-state`, `withnav-client-api`, `ratatui`, `crossterm`; never `withnav` |
| `withnav-provider` | the model access layer: the `models.json` catalogue and its model-list cache (`config.rs`, `catalog.rs`), canonical identities (`model_name.rs`), keys (`auth.rs`, with `auth/windows.rs` for the credential-file DACL), the config and data directories and their `WITHNAV_CONFIG_DIR` / `WITHNAV_DATA_DIR` overrides (`dirs.rs`), one `ModelClient` per endpoint (`client.rs`, `openai.rs`), the chat SSE adapter over `sse-stream` (`sse.rs`: delivers an unterminated last event, fails an event past `MAX_FRAME_BYTES`, 4 MiB) and the chat-completion accumulator (`lib.rs`), the FIM and System One wire clients (`fim.rs`, `systemone.rs`), the provider errors (`error.rs`). The `test-support` feature exposes `test_support` (scripted SSE bodies) to other crates' tests. | `withnav-client-api`, `instinct-flow`, `reqwest`, `sse-stream`, `tokio`, `serde_json`; no `withnav`, no axum, no rusqlite, no ratatui |
| `withnav-harness` | the session harness, every module of the Modules table below except `app/`, `navigator/` and `server/`: the agent loop and its tools, the bus, the session service and its SQLite history, MCP, flows, permissions, memory, secrets, settings, the provider assignments. A host composes its sessions through `agent::host::HostComposition` and passes its own directories in `session::SessionConfig`. The `test-support` feature exposes the test points and the test-only service accessors to the hosts' tests. Its build script computes the same `WITHNAV_VERSION` as the root's. | `withnav-provider`, `withnav-client-api`, `withnav-client-state`, `instinct-flow`, `rmcp`, `rusqlite`, `reqwest`, `tokio`; no `withnav`, no axum, no tower-lsp |
| `withnav-session-http` | the session operations over HTTP that every host of the harness serves the same way: request bodies, the server-assigned sender and a posted message's command (`request.rs`), create and resume validation (`create.rs`), the list body (`listing.rs`), the model catalogue body (`catalog.rs`), the permission answer mapping (`permission.rs`), and a subscription as SSE with `id:` = `seq`, `Last-Event-ID` resume, the `resync` frame and keep-alive (`sse.rs`). Plain functions returning `Result<Body, ServerError>`, no router: each host keeps its URLs, guards, session scope and error mapping. Its manifest is pinned by `tests/boundaries.rs`: no product crate, no feature `withnav` does not already enable. | `withnav-harness`, `withnav-client-api`, `axum`, `futures`; never `withnav` or an `assistant*` crate |
| `assistant` | Bosco, the personal assistant: the `bosco` program. `serve` runs the engine and one session service per persona, and serves its web interface and its Telegram client. The header of each module says what it owns; `ARCHITECTURE.md` says where new code goes. | `withnav-harness`, `withnav-session-http`, `withnav-client-api`; never `withnav` |
| `instinct-flow` | the flow engine alone: definitions, validation and evaluation; a flow proposes actions and never applies them | no crate of this workspace |
| `assistant-api` | the wire contracts shared by Bosco's processes | no crate of this workspace |
| `assistant-core` | Bosco's pure rules: definitions, N0 expressions, kanban, displays, extensions; no I/O | `assistant-api` |
| `assistant-engine` | Bosco's runtime: its SQLite store, admission of events, workflow runs, the board, and the ports the host implements | `assistant-api`, `assistant-core` |
| `assistant-n1-worker` | the process that runs one small program under limits (a workflow's transform, or one call of an extension), and the supervisor that starts and stops it | `assistant-api` |
| `withnav` (root) | the editor host (`navigator/`), the HTTP server (`server/`), the `nav` commands (`app/`) and `nav tui` (`src/app/tui.rs`), which connects to the owner and calls `withnav_tui::run`; `src/lib.rs` re-exports the harness modules so every `withnav::<module>` path still resolves | all of the above but `assistant` |

The root re-exports the moved wire types at their old paths (`bus::event`, `provider`,
`tools::ToolStatus`, `agent::permissions`). The server and the root keep their own copies of the
route bodies.

Sources: the workspace `Cargo.toml` files, the `cargo metadata` output above,
`crates/withnav-session-http/tests/boundaries.rs`.
