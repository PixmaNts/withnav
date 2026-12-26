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
| `assistant` | Bosco, the personal assistant: the `bosco` program, whose `serve` runs the engine host and one session service per conversational persona on one listener (`web/`: `/api/v1` routes in Public, Read and Owner classes over `assistant-engine`; `web/conversations.rs`: the owner's conversations under `/api/v1/personas/{persona}/`, nav's session operations from `withnav-session-http` over that persona's own service and root, a conversation of another persona `404`, the grants of the persona's definition read-only at `.../tools`, with what one of its conversations offers its model while it runs (`?conversation=`, from `Service::advertised_tools`; informational, never authority), problems instead of nav's error bodies; browser pairing in `pairing.rs`, by a link minted in the terminal or by a browser already paired (`web/devices.rs`), the shared assistant UI embedded from `crates/assistant/web`, whose Conversation tab is nav web's chat built from `webui/src/chat.ts`), `pair` mints a pairing link, `seed-demo` fills a marked demo home; `health` and `ask` exercise the harness host (`dirs.rs`, `profile.rs`, `host.rs`; `health` also checks the persona definitions and roots); `persona_host.rs` starts one session service per persona (`start_only` for a subset), in the persona's root, whose tool ceiling is the grants of its definition (`personas.rs`: the `Roster` read from `<personas_dir>/<id>.md`, nav agent files parsed by the harness (`AgentDefinition::from_file_text`) with `mcp` and `root` header keys and the body as contract, built-ins embedded and written when absent, strict: tool names checked against `session::native_tool_names` and the engine tools (Coordinator only), refusing excluded tools; native names and exact MCP server/tool pairs, entered as exact wire names; mail extraction compiled and tool-less) and whose tool gate checks each action against the grants read at that moment (`grants.rs`: one composition constructor requires it; the roster backs it), and each file call (`read`, `grep`, `glob`, `write`, `edit`) on the target the harness bound it to before its decision (`Confinement`, over `assistant-core::confinement`: never a credential, Bosco's configuration, definitions or data, WithNav's directories or the earlier `bosco` ones; inside the root; outside it only in an owner conversation (`Presence`), through the harness's usual decision), with a session hook giving every session of the service its root as only writable root and no scratch or temporary folder and whose MCP servers are the granted ones `persona-mcp.json` declares, plain HTTP or wrapped in `"withnav"` for stdio and authenticated HTTP (`persona_mcp.rs`); `engine_tools.rs`: the Coordinator's native engine tools (`tasks_read`, `workflows_read`, `runs_read`, `cards_read` in every Coordinator session, `task_create` and `workflow_propose` only in the owner's conversations), installed by the Coordinator service's session hook over the engine the web routes share. `acp/`: the client that drives a declared outside agent over the Agent Client Protocol (version 1, hand-written JSON-RPC like `nav acp`): one process in its own group, one session, one prompt, permission questions relayed to the caller, everything bounded and never retried (`link.rs` the process and its lines, sharing the MCP environment, group stop and stderr redaction; `session.rs` the protocol; `calls.rs` the unfinished tool calls, so a permission request is shown whole or flagged; `mode.rs` the announced modes and the exact ids that are bypass). `acp_agents.rs` holds the agents the owner declares (`config/acp-agents.json`, a damaged file never rewritten) and the Coordinator's `acp_agent_draft`; `web/acp.rs` saves them and tries one on the owner's press (`probe`, no prompt). `agent_work.rs` gives them the Coordinator's work; `agent_asks.rs` holds the permission questions of the running works, answered once through `web/agent_asks.rs` or the cards of `telegram/approvals.rs`. | `withnav-harness`, `withnav-session-http`, `withnav-client-api`; never `withnav` |
| `instinct-flow` | the flow engine alone: definitions, validation and evaluation; a flow proposes actions and never applies them | no crate of this workspace |
| `assistant-api` | the wire contracts shared by Bosco's processes | no crate of this workspace |
| `assistant-core` | Bosco's pure rules: definitions, N0 expressions, kanban, displays, extensions; no I/O | `assistant-api` |
| `assistant-engine` | Bosco's runtime: its SQLite store and migrations, admission of events, workflow runs, the board, and the ports the host implements | `assistant-api`, `assistant-core` |
| `assistant-n1-worker` | the process that runs one small program under limits (a workflow's transform, or one call of an extension), and the supervisor that starts and stops it | `assistant-api` |
| `withnav` (root) | the editor host (`navigator/`), the HTTP server (`server/`), the `nav` commands (`app/`) and `nav tui` (`src/app/tui.rs`), which connects to the owner and calls `withnav_tui::run`; `src/lib.rs` re-exports the harness modules so every `withnav::<module>` path still resolves | all of the above but `assistant` |

The root re-exports the moved wire types at their old paths (`bus::event`, `provider`,
`tools::ToolStatus`, `agent::permissions`). The server and the root keep their own copies of the
route bodies.

Sources: the workspace `Cargo.toml` files, the `cargo metadata` output above,
`crates/withnav-session-http/tests/boundaries.rs`.
