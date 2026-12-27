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
    bosco["bosco<br>web routes, personas, telegram, vault"]
    api["bosco-api<br>wire contracts"]
    core["bosco-core<br>pure rules: kanban, N0, displays"]
    engine["bosco-engine<br>SQLite store and its schema, runs, questions"]
    n1["bosco-n1-worker<br>one bounded process per program"]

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
    bosco --> harness
    bosco --> sessionhttp
    bosco --> clientapi
    bosco --> instinct
    bosco --> api
    bosco --> core
    bosco --> engine
    bosco --> n1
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

- **Wire contracts sit at the bottom.** `withnav-client-api` and `bosco-api` depend on no crate
  of the workspace.
- **Bosco reuses the harness, not the root.** `bosco` never depends on `withnav`; it adds its
  own `bosco-engine`, `bosco-core`, `bosco-api` and `bosco-n1-worker`.

## What each crate owns

A short line per crate, then the files of those that need them. Where new code goes is in
[ARCHITECTURE.md](../../ARCHITECTURE.md#where-new-code-goes).

| Crate | Owns | Depends on (normal dependencies) |
| --- | --- | --- |
| [`withnav-client-api`](#withnav-client-api) | the wire contract, data only | no crate of this workspace |
| [`withnav-client`](#withnav-client) | the Rust HTTP and SSE client of the session server | `withnav-client-api` |
| [`withnav-client-state`](#withnav-client-state) | one conversation rebuilt from its events | `withnav-client-api` |
| `withnav-tui` | the ratatui client: input and editor, reducer, views, themes, the settings screen, the runtime loop and the effects | `withnav-client`, `withnav-client-state`, `withnav-client-api`; never `withnav` |
| [`withnav-provider`](#withnav-provider) | the model access layer | `withnav-client-api`, `instinct-flow` |
| [`withnav-harness`](#withnav-harness) | the session harness | `withnav-provider`, `withnav-client-api`, `withnav-client-state`, `instinct-flow` |
| [`withnav-session-http`](#withnav-session-http) | the session operations over HTTP, the same for every host | `withnav-harness`, `withnav-client-api` |
| `instinct-flow` | the flow engine alone: definitions, validation and evaluation; a flow proposes actions and never applies them | no crate of this workspace |
| `bosco` | the `bosco` program: `serve` runs the engine and one session service per persona, and serves the web interface and Telegram. The header of each module says what it owns | `withnav-harness`, `withnav-session-http`, `withnav-client-api`, `instinct-flow`, `bosco-*`; never `withnav` |
| `bosco-api` | the wire contracts shared by Bosco's processes | no crate of this workspace |
| `bosco-core` | Bosco's pure rules: definitions, N0 expressions, kanban, displays, apps; no I/O | `bosco-api` |
| `bosco-engine` | Bosco's runtime: its SQLite store, admission of events, workflow runs, the board, and the ports the host implements | `bosco-api`, `bosco-core` |
| `bosco-n1-worker` | the process that runs one small program under limits (a workflow's transform, or one call of an app), and the supervisor that starts and stops it | `bosco-api` |
| `withnav` (root) | the editor host (`navigator/`), the HTTP server (`server/`), the `nav` commands (`app/`) and `nav tui` (`src/app/tui.rs`, which connects to the owner and calls `withnav_tui::run`); `src/lib.rs` re-exports the harness modules so every `withnav::<module>` path still resolves | all of the above but `bosco*` |

### `withnav-client-api`

Data only: no tokio, no reqwest, no ratatui (`serde`, `serde_json`, `ulid`, `time`, `thiserror`).

- `event.rs`: the event envelope and every payload.
- `protocol.rs`, `settings.rs`: the HTTP request and response bodies.
- `ledger.rs`: the session ledger and its bounds.
- `goal.rs`: the session goal, its bounds, its two event payloads and `GoalLog`, the fold of its events.
- `provider.rs`, `tools.rs`, `permissions.rs`, `command.rs`: the value types they refer to.

### `withnav-client`

- `client.rs`: the HTTP client.
- `stream.rs`: the SSE subscription with reconnect and `Last-Event-ID` resume. It yields its own
  `StreamEvent` and ends on a frame past `MAX_FRAME_BYTES` (4 MiB, counted since the last blank line).

### `withnav-client-state`

Blocks, activity, the model selection, child agents and pending requests (`apply_envelope`,
`SessionState`). No I/O and no terminal: no tokio, no reqwest, no ratatui.

### `withnav-provider`

No `withnav`, no axum, no rusqlite, no ratatui.

- `config.rs`, `catalog.rs`: the `models.json` catalogue and its model-list cache.
- `model_name.rs`: canonical identities.
- `auth.rs`, `auth/windows.rs`: keys, and the credential-file DACL.
- `dirs.rs`: the config and data directories and their `WITHNAV_CONFIG_DIR` / `WITHNAV_DATA_DIR` overrides.
- `client.rs`, `openai.rs`: one `ModelClient` per endpoint.
- `sse.rs`: the chat SSE adapter over `sse-stream`. It delivers an unterminated last event and fails
  an event past `MAX_FRAME_BYTES` (4 MiB). `lib.rs` accumulates the chat completion.
- `fim.rs`, `systemone.rs`: the FIM and System One wire clients. `error.rs`: the provider errors.
- The `test-support` feature exposes `test_support` (scripted SSE bodies) to other crates' tests.

### `withnav-harness`

Every module of the [Modules table](../../ARCHITECTURE.md#modules) except `app/`, `navigator/` and `server/`: the agent
loop and its tools, the bus, the session service and its SQLite history, MCP, flows, permissions,
memory, secrets, settings, the provider assignments.

- A host composes its sessions through `agent::host::HostComposition` and passes its own
  directories in `session::SessionConfig`.
- The `test-support` feature exposes the test points and the test-only service accessors to the
  hosts' tests.
- Its build script computes the same `WITHNAV_VERSION` as the root's.
- No `withnav`, no axum, no tower-lsp.

### `withnav-session-http`

Plain functions returning `Result<Body, ServerError>`, no router: each host keeps its URLs, guards,
session scope and error mapping.

- `request.rs`: request bodies, the server-assigned sender and a posted message's command.
- `create.rs`: create and resume validation.
- `listing.rs`, `catalog.rs`: the list body and the model catalogue body.
- `permission.rs`: the permission answer mapping.
- `sse.rs`: a subscription as SSE with `id:` = `seq`, `Last-Event-ID` resume, the `resync` frame and
  keep-alive.

Its manifest is pinned by `tests/boundaries.rs`: no product crate, no feature `withnav` does not
already enable.

The root re-exports the moved wire types at their old paths (`bus::event`, `provider`,
`tools::ToolStatus`, `agent::permissions`). The server and the root keep their own copies of the
route bodies.

Sources: the workspace `Cargo.toml` files, the `cargo metadata` output above,
`crates/withnav-session-http/tests/boundaries.rs`.
