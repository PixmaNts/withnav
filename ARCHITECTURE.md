# Architecture

The map of WithNav's codebase: what runs, which module owns what, how data flows, and where new code
goes. Vocabulary is defined in [`CONTEXT.md`](CONTEXT.md); the decisions behind this shape are in
[`docs/adr/`](docs/adr/). Read this before adding a module or a helper: most past duplication came
from agents who did not know the piece already existed.

This file is the one map of the code, kept with it. The other documents are listed in
[`docs/README.md`](docs/README.md). One of them does not describe the code: the target design of
November 2026 ([`docs/architecture/v1/`](docs/architecture/v1/README.md)), whose future is not decided.

Layers, models and agents follow [ADR 0011](docs/adr/0011-layers-models-and-agent-overrides.md);
their contract is in [Selection and wire ownership](#selection-and-wire-ownership).

## Principles

- **Judgement lives in prompts, agents, skills and flows; code keeps the invariants**: protocol
  validation, permission boundaries, process lifecycle, cancellation, durable order, bounds and path
  checks.
- **A proxy is never taken for success.** `task.done` says that the agent finished answering, not that
  the work is right. Nothing forces an agent to continue because a list is not empty or tokens remain,
  and it can always stop honestly: a final answer, or a question (`ask`).
- **An agent never blocks on another.** A subagent runs in the background and its result is delivered
  later (ADR 0009). A message is accepted while a turn runs.
- **The loop and the model client are written here**, on `reqwest`, not on an agent framework: streaming,
  cancellation, the assembly of tool calls and the points where a turn may pause are what this project
  must control, and a framework would have to be wrapped to give them back.

## What runs

```txt
VS Code ── vscode-withnav (TypeScript)
   │   ├─ LSP over stdio ── nav lsp (a bridge) ── GET /v1/lsp upgraded ─┐  edits, remarks, completion
   │   └─ HTTP + SSE, owner token (from withnav/serverInfo) ───────────┐ │  the conversation
   ▼                                                                   ▼ ▼
nav serve   (the one owner of withnav.db, started in the background by the first client, ADR 0041;
             the LSP and HTTP channels meet in this process, one LSP connection per editor)
   ├─ navigator/   Language Server, the four layers, editor flows, log, replay
   ├─ server/      session HTTP/SSE API, SQLite conversation history
   │  ── below: the shared harness, crates/withnav-harness, re-exported at the same paths ──
   ├─ bus/         per-session sequencer, event envelopes, inboxes, the agent runtime task
   ├─ agent/       the coding-agent loop (the cognition runs on it)
   ├─ tools/       nine registry tools: read, write, edit, grep, glob, fetch, bash, ask, request_secret; each session adds `skill`
   ├─ secrets/     the Captain's secrets: store, bash environment, redaction
   ├─ mcp/         service-owned stdio and HTTP clients; root tools refreshed between turns, child tools frozen
   └─ provider/    model access, re-exported from withnav-provider (config, auth, one HTTP client, chat SSE, FIM, System One) plus the assignments and layers that read `config.json`

bosco      (the personal assistant: a second product on the same harness, its own directories,
            no editor; its own engine tools, `crates/assistant/src/engine_tools.rs`; `crates/assistant`)
   └─ withnav-harness (Service::with_composition with Bosco's HostComposition)

nav tui, nav web, nav run, nav permissions, nav doctor, nav acp (stdio adapter for ACP clients)
          (clients of `nav serve` through `app/connect.rs`; `nav tui --url` reaches any server)
   └─ withnav-tui → withnav-client (HTTP + SSE) → withnav-client-api (wire contract)
                 └→ withnav-client-state (events → conversation state)
```

The single binary, `nav` (`src/main.rs`, `src/app.rs`), is a thin CLI over the same library:
`lsp` (the editor server above, or offline `lsp replay`), `run` (one task in a terminal),
`serve` (the session server alone), `auth`, `tui` (the terminal
chat client, a separate crate: see Workspace crates) and `web` (the browser chat client, below), `acp` (`app/acp/`: an Agent Client Protocol version 1 adapter on stdin and stdout, one task per open session turning its event stream into `session/update`; it holds no state the server does not have, and writes its own JSON-RPC because the protocol's crates enable `serde_json/preserve_order` for the whole workspace). `POST /v1/sessions/{id}/cancel` (`Service::cancel_turn`) cancels a turn and keeps the session. `nav run` exits 3 when permission is required and 130 when interrupted.

## Workspace crates

The root package `withnav` is the editor host, the HTTP server and the `nav` binary; the session
harness they run on (the agent loop, tools, bus, session service, MCP, flows, permissions, memory,
secrets) is `withnav-harness`, which a second product, `bosco`, also runs on. The terminal client is
split into four crates under `crates/` so that a change to it rebuilds and tests without the
server (`cargo test -p withnav-tui` does not compile `withnav`); the model access layer is a fifth,
`withnav-provider` (`cargo test -p withnav-provider` does not compile `withnav` either).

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
| `assistant-core` | Bosco's pure rules: definitions, N0 expressions, kanban, guard, displays, extensions; no I/O | `assistant-api` |
| `assistant-engine` | Bosco's runtime: its SQLite store and migrations, admission of events, workflow runs, the board, and the ports the host implements | `assistant-api`, `assistant-core` |
| `bosco-n1-worker` | the process that runs one small program under limits (a workflow's transform, or one call of an extension), and the supervisor that starts and stops it | `assistant-api` |
| `withnav` (root) | the editor host (`navigator/`), the HTTP server (`server/`), the `nav` commands (`app/`) and `nav tui` (`src/app/tui.rs`), which connects to the owner and calls `withnav_tui::run`; `src/lib.rs` re-exports the harness modules so every `withnav::<module>` path still resolves | all of the above but `assistant` |

Dependencies point one way: `withnav` → `withnav-tui` → `withnav-client`, `withnav-client-state` →
`withnav-client-api`, `withnav` → `withnav-harness` → `withnav-provider` → `withnav-client-api`, and
`withnav`, `assistant` → `withnav-session-http` → `withnav-harness`, and
`assistant` → `withnav-harness` (`cargo tree -p withnav-harness -e normal` and `cargo tree -p assistant
-e normal` show no `withnav v`, no axum). A crate never imports
one that depends on it, and `withnav-tui` and `withnav-provider` never import the root
(`cargo tree -p withnav-tui -e normal` and `cargo tree -p withnav-provider -e normal` show no `withnav v`). The server and the root keep their own
copies of the route bodies; the root re-exports the moved wire types at their old paths
(`bus::event`, `provider`, `tools::ToolStatus`, `agent::permissions`) so server code is unchanged.

What the terminal client needs from the machine goes through the `TuiHost` trait in `TuiOptions`,
implemented by `Host` in `src/app/tui.rs`: the saved theme and favourite models (`settings::load`,
`save_tui_theme`, `save_tui_favorite_models`), the workspace's git state (`workspace::git::read`,
converted to the TUI's own `GitStatus` and `Change`) and the home folder (`paths::home_dir`). The
settings file format and its atomic save stay in `settings.rs`; the TUI never opens the file.

## Modules

Dependencies point down this list. A module never imports one above it. `app/`, `navigator/` and
`server/` are the root's; every other module lives in `crates/withnav-harness/src/` and is
re-exported by the root at the same path. A harness item a host needs is `pub`; one only a host's
tests need is gated on `any(test, feature = "test-support")` and `#[doc(hidden)]`.

| Module | Owns | Does not own |
| --- | --- | --- |
| `mcp/` | global stdio and Streamable HTTP MCP servers: configuration under `mcp` in `config.json` (`config.rs`), the shared `McpManager`, bounded discovery and tool-list refresh, process-group supervision and the HTTP connection (`connection.rs`), provider-safe `mcp__<server>__<tool>` names and schemas, cancellable bounded calls (`tool.rs`), the `list_resources`/`read_resource` tools of a server that offers resources (`resource.rs`), its prompts as `/<server>:<prompt>` commands: discovery, argument checks, the bounded prompt block (`prompt.rs`), output redaction (`redaction.rs`), the clients' redacted status snapshot and its change `watch` | permission policy (an MCP tool called by an agent is decided like any other), session persistence, OAuth, publishing to sessions (`session/mcp.rs`), applying an idle session's registry refresh (`bus/runtime/mcp_tools.rs`) |
| `permission/` | the permission model of ADR 0015, shared by the agent loop and `nav permissions`: the SQLite tables in `withnav.db` (`store.rs`), rules and their matching (`rules.rs`), the decision history (`decisions.rs`), skill and flow validations (`validation.rs`), shell splitting and arity prefixes (`shell.rs`), the fixed floor (`floor.rs`) and the decision order (`decide.rs`: a pure `decide` over a `PermissionFlows` trait, plus `DoomTracker`) | running tools, flows, events |
| `memory/` | the memory register in `withnav.db` (`MemoryStore`, `store.rs`: its own connection, WAL, 5 s busy timeout, immediate write transactions): memory items and their append-only versions with expected-version writes, widening checks and current-only search (`items.rs`); projects identified by their git common directory or folder (`projects::identity`, git bounded by a 2 s deadline), groups, the one active project of a session, proposed/applied/rejected membership changes and their history (`projects.rs`) | permissions, flows and the agent: it imports none of them and its text never enters the permission input, so memory can never authorize a tool call; commands, routes and tools; redacting secrets (its callers do, before storing) |
| `flows/` | the flow store (built-in, global and workspace definitions, validation-gated loading, reload marker; `store.rs`), the runtime that evaluates a trigger, aggregates the permission verdicts and runs the compiled-in protected check (`runtime.rs`), the host's flow profile (`profile.rs`: the catalogue, built-ins, inputs read from workspace files and the legacy pipeline conversion a store and runtime load with; `FlowProfile::withnav` keeps WithNav's, another host passes its own through `HostComposition::flows`), the built-in flows (`builtin/`), run records, redaction, the decision client to Instinct | the decision order, which lives in `permission/`; the navigator's intent reader and editor evaluator |
| `app/` | `nav` command dispatch; `entry.rs` selects stderr-only LSP logging; `lsp.rs` dispatches editor startup and offline replay | language-server wiring and replay reports, which live in `navigator/` |
| `settings.rs` | the user settings file `<config_dir>/config.json`: `load`, atomic `save` that keeps keys it does not know; each client reads its own key (`tui.theme`) | what a setting means |
| `provider/` | `crates/withnav-harness/src/provider/mod.rs` re-exports the `withnav-provider` crate (the `models.json` catalogue in `config.rs`/`load_models`, `model_name.rs`, keys in `auth.rs`, `ModelClient` in `client.rs`, the chat SSE decoder, the FIM and System One clients, the provider errors) at its old paths, and adds `provider::assignments` and `provider::layers`, which live in `crates/withnav-harness/src/assignments.rs` and `crates/withnav-harness/src/layers.rs` because they read `config.json`: pure assignment resolution and the lower-layer clients built from it | the wire clients themselves, which are in `crates/withnav-provider/` |
| `secrets/` | the Captain's secrets (`SecretStore`: session-scoped in memory, workspace-scoped also in `<data dir>/credentials/secrets.json`, 0600, plain text, with expiry), reserved names, the per-tree `SecretAccess` a `ToolContext` carries (the `bash` environment, `[secret NAME]` redaction of exact values of 8+ characters), the metadata texts the model reads (`file.rs`: the atomic private file) | the answer route (`session/secrets.rs`), the tool (`tools/secret.rs`) |
| `tools/` | the tool trait, registry, path validation (`validate_path`), and the nine registry tools; `glob.rs` provides bounded file search, `fetch.rs` provides bounded HTTP(S) GET, `task.rs` starts a background subagent, `win_path.rs` (Windows only) normalizes paths and refuses UNC, device and alternate-stream targets; file tools use `ToolContext`'s writable and read-only roots (`read`/`grep`/`glob` accept both, `write`/`edit` only the writable roots); `bash` starts in the workspace but is not confined to these roots | which tools a session gets; the per-session `skill` tool is installed by `agent/` |
| `agent/` | `AgentActor` (transcript, the pending interaction (an `ask` or a permission request), the permission store, optional role prompt, the rules and skills snapshots), `run_agent` and `resolve_permission` with one `AgentEvent` observer, the permission decision of each tool call (`authorize.rs`: the input of `permission::decide`, the session's permission flows, the decision table and the `PermissionRequest`; the rules, floor and shell splitting live in `crates/withnav-harness/src/permission/`), the wire types of a question (`permissions.rs`: `PermissionRequest`, `PermissionDecision`, `Scope`), request building, the context budget (`context.rs`: the estimate by category, `Budget::compute`, `ContextTracker`), compaction (`compaction.rs`: plan, checkpoint, effective history; `compaction/summary.rs`: the summary request and `prepare`), the local instructions (`instructions.rs`: `AGENTS.md`/`CLAUDE.md`/`rules.md` discovery, caps, diagnostics), the skills (`skills.rs`: `SKILL.md` discovery and precedence; `skills/`: frontmatter, the bounded catalog message, the `skill` tool), the agent definitions (`definitions.rs`: built-in `build`/`plan`/`vigie`/`lux` and the `.md` loader with its precedence and reserved names; `selection.rs`: the agent a session runs as, switchable only between turns), the host composition (`host.rs`: the request contract, the tool ceiling checked wherever a tool is advertised or dispatched, an optional tool gate the loop consults before every dispatch, skill read, yield, question and saved rule (WithNav has none), a fixed agent roster or discovery, local instructions on or off, the flow profile, the compaction summary instructions; WithNav's by default, another host passes its own through `Service::with_composition`) | events, persistence |
| `bus/` | ordering: the sequencer gives every event its `seq`; envelopes and the event catalog (`event.rs`); commands and inboxes; the runtime task that drives `run_agent` and publishes events; `runtime/bypass.rs`: the `Control::Bypass` handler (durable `session.bypass` commit, then the live state, then the eligible pending request) | HTTP, storage |
| `session/` | the `Service` (registry/router, `service.rs`; `set_bypass` sets a root and then its live children under the root's bypass gate, which child creation also takes, and a resume appends `session.bypass` off before its runtime starts), child creation and parent policy snapshot, result delivery callbacks and owner permission routing, tree teardown (`lifecycle.rs`), actor construction (`actor.rs`), the SQLite history (`store.rs`, including `child_links`, terminal CAS and completion outbox), the shared permission store, the session's permission flows and the parent's Captain evidence for a child, primary agent selection, per-agent model/variant overrides and editor context, the session ledger (`ledger.rs`: `fold` over the stored events, `digest`, `Service::ledger`), the `/goal` command (`goal.rs`), the shadow completion check of the goal's criteria (`goal_check.rs`) | HTTP, SSE, lower-layer assignment ownership |
| `server/` | HTTP routes and SSE with `Last-Event-ID` resume (handlers here, the shared parsing, bodies and SSE framing in `withnav-session-http`); `AppState` wraps the `Service`; `web.rs`: the embedded browser-client files, workspace listing/hide/unhide and optional session-tree deletion, `GET /v1/intent`; `mcp_app.rs`: MCP app documents served once under their own CSP (below) | session state, the model layers |
| `workspace/` | what is known of a workspace directory regardless of any session: `git.rs` reads its branch and changed files (`git status -z`, bounded by a deadline, `None` outside a repository), and `worktrees.rs` lists the other git worktrees of its repository (`git worktree list --porcelain -z`, empty when git or the repository is missing); used by the terminal client's header and panel (through `TuiHost`) and by `GET /v1/workspaces` | sessions, HTTP |
| `navigator/` | everything the Captain perceives as the navigator, below | session internals |

### Inside `navigator/`

| File | Responsibility |
| --- | --- |
| `lsp/` | the `LanguageServer` adapter and custom `withnav/*` methods (`mod.rs`), wire types (`protocol.rs`), URI to path (`uri.rs`). Thin: it delegates to `runtime`. |
| `runtime/` | the shared state behind the LSP: idle timers, the conversation-turn listener, trigger evaluation (`trigger.rs`), the editor flows and their effects (`flows.rs`: a remark, or a `wake` / `inject_note` note posted to the conversation through the feed), remark delivery (`delivery.rs`), reflex-facing calls (`inline.rs`) |
| `document.rs` | one `OpenDocument` per uri (text, baseline, version, diagnostics, edit history) and the `snapshot` a trigger reads |
| `reflex.rs` | inline suggestions: position conversion, prefix and suffix caps, debounce, staleness, and the reflex-context cache |
| `metacognition/` | the one `Metacognition` implementation: remark prompt and tool loop with its budget (`mod.rs`), answer parsing (`answer.rs`, over the shared JSON answer extraction in `crates/withnav-harness/src/answer_json.rs` that the goal check, the permission review and the root watchdog also use), the read/grep tools (`tools.rs`), the reflex-context producer and its prompt (`reflex_context.rs`) |
| `replay/` | offline replay of historical decision captures through built-in editor flows (`flows.rs`); no model calls or effects |
| `log.rs` | the JSONL decision log: record types, `PendingTrigger::finish` (the only writer of trigger records) |
| `conversation.rs` | `ConversationFeed`: the conversations of one workspace, their digest, the ask guard, wakes, Captain-turn events; which conversation each editor connection shows (one binding per editor, set by `withnav/conversation`, incarnation-checked) |
| `intent.rs` | `.withnav/intent.md`: read, section-wise atomic write, and the cognition's `intent` tool |
| `reveal.rs` | the cognition's `reveal` tool: validates a workspace file (optional symbol, line, editor-group placement), then asks the editor through the `ConversationFeed`'s editor slot, a `withnav/reveal` LSP request answered by `vscode-withnav/src/reveal.ts`; an impossible placement comes back as a tool error |
| `ports.rs` | the model seams (`FimModel`, `Metacognition`, `ReflexContextModel`) and `ModelError` |
| `models.rs` | adapters from the provider clients to those seams |
| `bootstrap.rs` | editor-connection wiring inside the owner: `Shared` (workspace feeds, model clients, tracked connections joined at shutdown) and `serve_connection`, which builds each lower layer from the connection's initialize workspace catalogue and serves the navigator over the upgraded `/v1/lsp` stream; it never starts a server of its own |

### Inside `crates/withnav-tui/`

The terminal client of the session server: HTTP for commands, SSE for events, nothing else. It
imports the wire types of `withnav-client-api` and no server internals. Paths below are under
`crates/withnav-tui/src/` unless a crate is named. Several conversations can be open at
once; each is shown in the left sidebar and streams in the background.

Subagents are real, read-only child sessions nested under their parent. Parent events reconstruct
their agent, delegated goal, completion and permission state; session lists seed known links without
inventing goals. Lightweight child-stream watches read budget yields even before a transcript is
opened. `alt+s` opens a searchable list using the same popup style, also when the sidebar is hidden
below 80 columns. Opening a child only reads metadata and subscribes to replay plus live events:
it never resumes the child or sends it messages or commands. Its header names its parent, agent
and reported model; the message box is disabled. `alt+w` closes it and returns to its open parent.
Child stop and `alt+c` continue requests are confirmed in a popup; refusals keep the reported state
and show the server's error. Child permissions remain in the parent's conversation and use its
permission endpoint. A completion is one short notice; messages sourced from `user:subagent` are
labelled as untrusted subagent output. Optional delivery fields and `subagent.watchdog` payloads
are read without depending on a newer server event enum. Missing data is not guessed.

| File | Responsibility |
| --- | --- |
| `lib.rs` | `TuiOptions`, `TuiHost` (settings, git, home folder: implemented by the root), `TuiError`, `run` |
| `git.rs` | `GitStatus`, `Change` and `MAX_FILES`: the TUI's own shape of the workspace's git state, converted by the host |
| `protocol.rs` | the wire bodies the client sends and receives, and the three message types of the loop: `Action` (what the user asked), `Effect` (I/O the reducer wants), `ClientEvent` (what came back, tagged with a `Generation`) |
| `state.rs` | `State`: the open `Tab`s (each with its conversation projection, session, model, variant, agent, activity, generation, draft, transcript position and unread mark) and what they share (catalog, session list, server commands, workspace); it derefs to the active tab. `UiState` (overlay, scroll, selection, what the variant list is for, sidebar and right column shown); data only |
| `withnav-client/src/client.rs` | the HTTP client: models, sessions, create/resume, send, stop, the context and the ledger, the command list and a command run, a permission answer (409 `permission_stale` read as stale), open the event stream; send failures split into rejected and uncertain |
| `config.rs` | Settings HTTP wire types and data-only editing state: six ordered sections, rows, summaries, filtering, staged changes, sequential revision-carrying writes, stale reload and validation errors. `State.config` owns it; `UiState.screen == Screen::Config` routes to Settings instead of the session transcript. `UiState.settings_target` gives the shared model picker its settings key, API filter and title. No server/settings internals or rendering. |
| `withnav-client/src/stream.rs` | one SSE subscription: decoding, reconnect with backoff, resume after the last seq, cancellation |
| `reducer/mod.rs` | `update`: `ClientEvent` to `State` changes and new `Effect`s; routes each event to the tab holding its generation, marks a background tab unread, drops events no tab holds |
| `withnav-client-state/src/envelope.rs` | `EventEnvelope` to blocks: steps, tools (planned, running, settled), usage, errors, command results and permission prompts; authoritative selection from `model.changed`, with `session.agent_changed` secondary; catalog refresh never overwrites selection. Pending `/model` is correlated to its operation id and ends only on its result/change, replacement, stop, end or tab close. Events and replay never send commands; a deferred target is named only from a matching pending operation or reported model identity. |
| `withnav-client-state/src/command.rs` | `outcome_text`: a command result as the short text the transcript shows, in the client's own words; `tokens` for `42k` / `1M` |
| `reducer/actions.rs` | `handle_action`: `Action` to `UiState`/`State` changes and `Effect`s; opening (at most nine), switching and closing tabs; server commands, agent/model/variant picks: live `/model <gateway/id>` changes the current agent's model (server applies target default variant), refused with a reason while an interaction waits; empty tabs choose an agent and optional overrides for creation |
| `withnav-client-state/src/text.rs` | `strip_controls`, applied to every piece of model and tool text |
| `input.rs` | the `Editor` and `route_key`/`route_paste`: keys to editor edits or `Action`s; the open permission request's `y`/`a`/`n` and deny message; the second enter before text that would cancel it |
| `commands.rs` | the command catalog, the key help and the key to `Action` map; `palette`, the client's and the server's commands in one list; `route`, the server's prefix rule (a slash in the first column, `//text` is the literal `/text`) with the client's own commands kept local and their arguments checked; `variant_choices`, the rows of the variant list |
| `runtime.rs` | `Runtime`: owns state, editor, client and streams; runs an event's effects for the tab it reached; the event loop with its frame tick |
| `runtime/effects.rs` | `Executor`: runs each `Effect` in a task and reports a tagged `ClientEvent`; owns one live stream per tab generation and stops those no tab holds |
| `runtime/tests.rs`, `test_host.rs` | executor and loop tests with no terminal and a dead server; a host that keeps the theme and favourites in a `config.json` so saves can be observed |
| `tests/` | reducer fixtures (`fixtures/tui/*.jsonl`), render snapshots (`snapshots/`), wire-shape and selection tests: they build state and render, no server. Tests that start a real server stay in the root `tests/` (`tui_e2e.rs`, `tui_transport.rs`, `tui_bypass.rs`, `tui_config.rs`, `tui_cli.rs`) |
| `terminal.rs` | raw mode, alternate screen, bracketed paste and mouse capture, restored on exit and on panic |
| `theme.rs` | the eight themes (Tide Dark by default) (`ThemeId`, the `Theme` colour roles), the RGB `blend` for tints, and the semantic styles the views draw with |
| `view/mod.rs` | `draw`: layout of header, sidebar, transcript, right panel, status line, editor, key bar and overlays; the key bar lists the keys that apply now, the prompt's while one waits |
| `view/header.rs` | the header row: `◆ withnav`, workspace, git branch and change count, `▌agent` in its colour, model · variant · context gauge, and an accepted model switch scheduled for after the turn; the path and model give way first |
| `view/panel.rs` | the right panel (36 columns, hidden under 140 unless `alt+r` asks): Agents and role, Context breakdown (a `goal` row while requests carry one) and last compaction, Goal (objective in at most three lines, status, criteria count, from the ledger), Ledger (turns and the last outcome, files touched with the last three, repeated failures with the worst; read on each stream connection, after each `turn.end` and after each `goal.updated`/`goal.cleared`, one read at a time), Skills listed and omitted, and Changes from git; a section with no data shows `—` |
| `view/sidebar.rs` | the left conversation sidebar: number, title, `<agent> · <state>`, unread mark, active tint and tab keys; hidden under 80 columns (`alt+b` also toggles it) |
| `view/transcript.rs` | block layout and drawing: messages by origin, steps, tools, errors, permission prompts, scroll and selection |
| `view/selection.rs`, `runtime/selection.rs` | the shared grapheme wrapping and transcript-only cell map; mouse selection, edge scrolling and bounded OSC 52 clipboard writes; whole-block copying keeps source Markdown and complete tool output |
| `view/permission.rs` | the inline permission prompt: tool and scope, a short preview of the call (a write's first lines, an edit's change, a command, a URL), the answer keys or the outcome |
| `view/tool.rs` | the one-line summary and the expanded output of a tool call |
| `view/markdown.rs` | markdown to styled lines, cached per block revision |
| `view/text.rs` | terminal-column measurement and grapheme-safe truncation and padding |
| `view/status.rs` | the status line of the active tab: activity, connection, delivery warning, notice, session tokens; `context_gauge` and `shorten` (the home folder comes from `State.home`, set from the host), shared with the header |
| `view/pickers.rs` | model, variant, agent, session, command, theme and help overlays; models group by gateway/provider with search across collapsed groups and server-reported windows/variants. Live enter switches in place, `ctrl+n` opens a fresh tab; waiting/refused controls explain why. A long list scrolls to its selected row. `ctrl+f` marks a favorite; favorites (`tui.favorite_models` in `config.json`) are listed first in an always-open section that is also kept in each model's group. |

### The browser client (`nav web`)

`nav web` (`src/app/web.rs`) connects to the owner (`app/connect.rs`, starting it if needed), mints a
pairing code with the owner token (`POST /v1/pair`, with the launch workspaces), prints and opens
`http://127.0.0.1:<port>/#pair=<code>` with `xdg-open`/`open` unless `--no-open`, and exits. The page
strips the fragment at once and trades the code, single-use and valid 60 s, at the public
`POST /v1/pair/exchange` for a browser credential (12 h, `sessionStorage`, `Cache-Control: no-store`)
it sends as its bearer. `server/pairing.rs` keeps codes and credentials in memory, bounded; the
middleware accepts a credential wherever the owner token is accepted except the owner-only routes
(`/v1/shutdown`, `/v1/pair`, `/v1/lsp`). The owner token never reaches a URL, a browser or argv.

The single-page app lives in `webui/`; its build output `webui/dist/` is committed and embedded in the
binary with `include_dir`, so `cargo build` needs no Node. The files are served by `server/web.rs` only
when `ServerConfig.web` is set (always by the owner, `nav serve`; tests may leave it `None`): `GET /` and any non-`/v1/` path return the file in `dist/`,
else `index.html`. Those paths and `/v1/health` need no token; every other `/v1/*` route still does,
and an unknown `/v1/` path is a 404, never the page. HTML carries a strict Content-Security-Policy,
`nosniff` and `no-referrer`.

The chat inside it (the conversation controller `session/useSessionChat.ts`, its stream, the
transcript, composer, model picker, cards and session rows) reaches the server only through a
`SessionClient` (`session/client.ts`): nav's (`session/navClient.ts`) wraps the bearer `api` and
`authHeaders`, and `session/useChat.ts` adds what only nav offers (bypass, secrets, commands, agents,
MCP status). `src/chat.ts` is the one credential-free entry other products build the chat from;
`src/chat.test.ts` fails if a module it reaches is the bearer client, its storage, or names
`sessionStorage` or a bearer. The composer hides and refuses what a client's server does not offer
(`ComposerCapabilities`: images, agents, themes, Delegate, server commands). Bosco's
Conversation tab (`crates/assistant/web/src/engine/conversation.tsx`) imports it as
`@withnav/chat` with one React and one React Query (Vite `dedupe`, TypeScript `paths`), over its
cookie client (`conversation-client.ts`: one client per persona over `/api/v1/personas/{persona}/`,
its query keys scoped by persona, CSRF header on mutations, problem `code` as the error reason, 401
signs out; a persona picker beside New conversation remounts the chat with the other persona's
client, cache and stream), inside a shadow root holding nav's `styles.css` and a token
bridge (`conversation.css`) so neither page's styles reach the other.

Two read endpoints serve the page, both behind the token: `GET /v1/workspaces` lists the launch
workspaces of the caller's browser credential (argument order, `launched:true`) and then the workspaces of the
history store (`HistoryStore::workspaces`: top-level conversations only, directories that no longer
exist skipped), each with its git branch and change count; `GET /v1/intent?workspace=` returns the
parsed `.withnav/intent.md`.

## Data flows

**A message, from the client to the model and back.**

```mermaid
sequenceDiagram
  participant C as Client
  participant S as server/routes.rs
  participant V as session Service
  participant Q as bus sequencer
  participant R as bus runtime
  participant A as run_agent
  participant M as ModelClient
  C->>S: POST /v1/sessions/{id}/messages
  S->>V: send (skill, images, secrets hidden)
  V->>Q: accept_command
  Q->>Q: give it a seq, store it
  Q-->>C: SSE message.received
  Q->>R: inbox
  R->>A: start the turn
  loop each step
    A->>A: safe boundary, budget, image plan
    A->>M: chat_turn
    M-->>A: text, reasoning and tool-call deltas
    A->>A: decide, then run each tool call in turn
    A-->>R: AgentEvent
    R->>Q: publish
    Q-->>C: SSE llm.*, tool.*
  end
  R->>Q: turn.end
  Q-->>C: SSE turn.end
```

A step that finds the request over its budget goes back to the runtime, which compacts and carries the
same turn on. A tool call that needs the Captain ends the turn as yielded. The request and response
bodies are listed at the top of `src/server/routes.rs`, the event payloads in
`crates/withnav-client-api/src/event.rs`.

**Two records of one conversation.** `withnav.db` keeps the events, which clients replay, and the
transcript, which is what the model sees. Neither is rebuilt from the other. A resume loads the
transcript and its checkpoint, continues the event numbering, and restores a pending `ask`. A tool call
that had no result when the process stopped is settled as interrupted: it is never run again.

**What a request contains.** In this order: the agent contract, the role prompt of the primary agent,
the rules message, the skills catalog, then the history. Rules never override the contract or the role.
Rules, skills and agent files are read once, when a session is created or resumed, and no file watcher
exists: an edit takes effect at the next session or resume. The bounds are constants of the module that
reads: 16 KiB per rules file and 64 KiB in all (`instructions.rs`); 200 agent files per folder, 64 KiB
each (`definitions.rs`); for skills, 8 folder levels, 20,000 folder entries, about 8,192 tokens of
catalog and 256 characters per description (`skills.rs`, `skills/catalog.rs`).

Scratch roots default to private `$XDG_RUNTIME_DIR/withnav` (fallback `~/.cache/withnav/scratch`) and
shared `<temp_dir>/withnav`, snapshotted in `permissions.scratch_dirs`. Each is created with mode
0700 (Unix) and kept as its canonical path: a writable root and a temp root for the decision. Its
identity is not re-checked later; writes into it are ordinary file writes.

The fixed floor (`permission/floor.rs`) protects WithNav's `config.json`, `withnav.db` and global
flows directory: a write there needs the compiled-in protected check, asked once by the host and
passed to the flows, which never ask it again; anything else asks the Captain. Literal references in
bash are checked too, best effort: certain writes (redirections, output options, writer operands,
SQLite `.save`) are `Floor::Protected`; any other command naming a protected file is
`Floor::NamesProtected` and goes through the same check, which also passes a pure read; bash retains ambient access and cannot be fully confined. Scratch choice is inherited
from the parent's execution snapshot.

The other git worktrees of the workspace's repository are part of the project: `authorize` reads
them (`workspace/worktrees.rs`) on a call whose target falls outside the project or in the temp
directory, never at session start and never cached, and passes them as `FloorContext::worktree_roots`.
Reads, writes, `location` and `inside_project` then treat them as the workspace; the floor, written
rules and yolo apply as ever, and a link leaving a worktree resolves outside it.

An allowed write or edit is bound to the canonical file the decision was made for, without
expanding writable roots. Sessions install private scratch storage from `permissions.scratch_dirs`
(ordered absolute paths, private runtime/cache first, shared temp second; `[]` disables); the owned,
non-symlink 0700 directory is a writable root and counts as part of the project, including in child
sessions. A scratch directory that contains, or sits inside, the configuration directory is refused.

**Key to screen (terminal client).** A key reaches `runtime.rs`, which calls `input::route_key`: it
edits the editor or returns an `Action`. `reducer::handle_action` changes the state and returns
`Effect`s. The `Executor` runs each effect: an HTTP call through `client.rs`, or a subscription
through `stream.rs`. Each result comes back on one channel as a `ClientEvent` stamped with the
generation it was started in; `reducer::update` drops events of an older generation, folds the rest
into `State` (envelopes become blocks) and may return more effects. After each batch the loop calls
`view::draw`, which only reads the state. Starting or resuming a conversation in a tab bumps its
generation, so late results of its previous session are ignored. Picking a model for a live
conversation sends `/model <gateway/id>` on that same session; on an empty tab it changes the starting
configuration. A conversation is created on the first message, not before.

**Captain-selected skills.** `/skills` reads `GET /v1/sessions/{id}/skills`: the session snapshot's
catalog-listed names and descriptions, or a disabled reason when its agent disallows `skill`.
The searchable picker fills `/skill <name>` without sending anything. Sending adds a typed
`{type:"skill",name}` content block beside the Captain's text; with no request the text is
`Apply the <name> skill.`. Session admission resolves one listed skill through the skill tool's
bounded loader before accepting anything. The inbox appends its exact output as JSON in a
`<driver_selected_skill encoding="json">` block in the Captain's own user message. JSON escapes
`<`, `>` and `&`, so loaded text cannot close the delimiter. Unknown, omitted,
disabled or unreadable selections refuse the whole message; clients cannot supply loaded content.
The turn's pinned agent policy is checked again after admission: an intervening agent switch can
refuse the whole command before answering an ask, cancelling permission, changing the Captain task,
appending text or persisting child delivery. A durable `command.result` uses its command id as
operation id, causation and correlation; other queued commands proceed.
Policy pinning does not consume a pending ask or clear its permission slot or answer claim:
only accepted input or a matching answer starts interaction consumption. Replay task lookup
excludes correlated whole-message refusals, so resume and new children keep the real Captain task.
`message.received.selected_skill` records `{name,origin:"captain"}` for live and replayed clients.
No synthetic tool exchange or model-visible provenance argument is used. Selected instructions
stay with their Captain message through storage and latest-batch compaction protection. Multiple
queued Captain selections all stay verbatim even with interleaved navigator input. Discovery covers
the consecutive user-message run, but only Captain-provenance messages are protected, carried and
charged as irreducible. Non-Captain input retains its provenance in the unsummarized tail and may
be summarized before a checkpoint. If Captain selections cannot fit, the capacity error prevents the request; no
skill is silently truncated. Event text remains Captain text only for display.
This does not change the event catalog or execute a skill's scripts.

**Permission prompts (terminal client).** `permission.requested` adds a `BlockKind::Permission` to the
tab and its id to `Conversation::open_permissions`; the matching `permission.resolved` closes it and
settles the held tool (denied, or interrupted on a cancel or an expiry). Because both are durable
events, a replay or a reconnect rebuilds the same open requests. While one is open on the tab on
screen and the message is empty, `y`/`a`/`n` become `Action::AnswerPermission`; the reducer posts it once
(`Effect::AnswerPermission`) and the prompt stays until the stream says how it ended; a stale answer
drops it with a notice. Text sent meanwhile cancels the request on the server, so the first enter
only warns.

**Commands and agent controls (terminal client).** Typing `/` on an empty message puts the slash in
the editor and opens the palette, which follows the line: it lists the client's commands and the
server's (`GET /v1/commands`), filtered by the name typed so far, and puts itself away as soon as the
line holds more than a name (a space, an argument, `//`, a name nothing starts with). Enter on a line
starting with `/` goes through `commands::route`: the client's own commands (`/sessions`, `/theme`, `/new`, `/quit`…) act locally,
`//text` is sent as the message `/text`, and every other `/name` becomes `Effect::RunCommand`, a
`POST /v1/sessions/{id}/commands`. The editor is cleared once the server took it; the outcome comes back
on the stream as `command.result` and becomes a `BlockKind::Command`. The build/plan switch (tab on an
empty message) and `/variant` are `/agent` and `/variant` runs; the `/variant` list opens on the answer
to a bare `/variant`, so it shows the conversation's own offer. The tab's agent and variant change only
when the server says so (`model.changed`, command results, the session summary), so a
refusal leaves them as they were; each keeps the seq that last set it, and a summary read at an older
seq does not overwrite it. Before a conversation exists, the agent and the variant picked with
the model are sent in the create request instead.

**Tabs (terminal client).** Every tab has its own generation, never shared, and the executor keeps one
SSE stream per generation. An event is applied to the tab that holds its generation, whether it is on
screen or not (a background tab is then marked unread), and the effects it returns run with that tab's
session. New-conversation actions such as `/new`, `ctrl+n`, and `ctrl+n` in the model picker allocate
or reset a generation; `/sessions` opens or resumes a selected session in a tab. Picking a model for
a live conversation keeps its tab, generation and session and sends `/model <gateway/id>`; on an empty tab,
the model pick only sets its starting model and variant. Closing a tab drops its generation, so the runtime
cancels its stream and its late results are ignored; nothing is sent to the server. Before each action the runtime copies the editor into the active tab's draft; the
reducer puts the next tab's draft back with `Effect::SetEditor`. The context gauge is per tab too: each
conversation keeps its snapshot, its epoch and its retired incarnations, a `context.updated` or a
`FetchContext` answer lands on the tab whose generation it carries (without marking it unread), and the
status line shows the active tab's.

**Permission request to answer.** Before each tool call of an assistant message, `run_loop`
(`run_decided`) checks tool availability for the session and role and the call's arguments
(`preflight`), then makes ONE decision through `agent/authorize.rs`, which calls
`permission::decide`. The order is fixed and stated once, authoritatively, in ADR 0015 ("Decision
order"): yolo, a written `deny` rule, the fixed floor (`permission/floor.rs`: credentials ask, an
unresolvable path asks), the protected check (WithNav's `config.json`, `withnav.db` and global flows
directory), the doom-loop check (`DoomTracker`, reset at each `run_agent`), free reads inside the
readable roots and temporary writes, bypass, an `allow` rule on a call other than `bash` (the
call runs, `approved_by: rule`, without an Instinct evaluation; `bash` keeps the flow's judgement of
the line the prefix rule cannot foresee), then the permission flows and the Captain. The step
comments in `decide.rs` number the branches in this same order. No rule
means ask; there are no default rules, and a tool the decision does not know (an MCP tool, a role-less
actor's call) is judged like any other: no rule, ask. `bash` lines are split into commands
(`permission/shell.rs`) and each command's `rule_text` is matched; an opaque command matches no
`allow` or `ask` rule and offers no "Always". WithNav's own conversation controls (`task`,
`steer_subagent`, `decide_subagent`) act on the session and its children, whose own calls are decided,
and `intent` only rewrites the sections of `.withnav/intent.md` it owns (no path argument): they are
not decided.

The flows are reached through `PermissionFlows`, implemented by `authorize::SessionFlows` over the
session's `ToolCallFlows`: `flow` is `FlowRuntime::permission_pre_call` with the payload
`rule_effect`, `rule`, `commands {raw, normalized, prefix}`, `inside_project`, `protected`, the
active validated skill and `conversation.captain_messages` (`captain_messages_with_cut`); flows that
gave no verdict of their own apply the rule. `protected_check` is
`FlowRuntime::permission_protected_check`, the compiled-in node alone. Without a flow runtime the rule
applies and the protected check is `Unavailable`. Children get the same flows without their effects.
The built-in `permission-default` flow is enabled. The Captain's evidence is the session's own
Captain messages, the Captain's answers to `ask` (tool results marked `answered_by: captain`,
labelled with their question, never sent to the model) and, for a child, a snapshot of the parent's
Captain messages taken at creation and refreshed when the parent steers it; a delegated prompt or
steering text never counts as Captain evidence. It is supplied separately as
`conversation.delegation` (Parent-provenance transcript messages, stripped of attachments, newest
whole messages within 16 KiB, with a cut flag). The ordinary flow may accept the parent's request;
the protected check never reads delegation. A host gate may also supply the
request a turn is judged against (`ToolGate::request`, in place of what the transcript says), which
is how Bosco's delegated and task turns are judged against the owner's own words or a task he read,
never against another agent's goal. It may also word a call the decision does not let run (`ToolGate::refused`): for one that would be
asked, its answer refuses the call to the model instead of raising a question, which is how Bosco's
delegated and task turns go on with nobody there. Both the flow and the protected check also get
`conversation.recent` (`recent_with_cut`): the last 4 Captain and agent messages up to the Captain's last one, labelled
with their author, so a short Captain answer is read with the proposal it answers. Live request coverage reads
`conversation.current_request` (`current_request_with_cut`: from `AgentActor::request_start`, the message that began the turn running (not moved by the
answer to an `ask` or a correction sent while the turn runs, and distrusted, the request flagged cut, when `AgentActor::request_boundary` finds the transcript rewritten under it), or the last assistant message that ended a turn if later, the Captain's messages and answers to `ask`
since, so a correction joins the request, and neither an earlier request nor a turn that ended without a final message
(interruption, provider error, step limit) does). Its isolated template keeps approval claims
in the call separate from the Captain's words. `conversation.tool_trail` carries tool names and
outcomes, never arguments or output. `permissions.review` controls only the parallel second
opinion and defaults to `on`. `PERMISSION_PROJECTION` is 3 for live coverage. A skill is decided after its validation, with action `skill` and its
name as resource: a `deny` rule refuses it on both entry points, no rule loads it
(`approved_by: validation`), and a Captain selection counts as the Captain's request. A session
whose permission database cannot be opened starts with `permissions_unavailable` in its status,
shown beside yolo by every client. `Input::store` is explicitly absent: every call, reads included,
gets no rule, the floor applies, and the flow may allow. Bypass is disabled, proposals are empty,
and no decision is recorded (one warning at session creation). Yolo is unchanged. Stored decisions
are redacted (the flows' secret detection) before any field is bounded.

A call that runs carries `approved_by` (`rule`, `flow`, `captain`, `bypass`, `yolo`, or
`validation` for a validated skill no rule covers) and the
`permission_gate` evidence (normally `policy_version: 3`, rule id, flow verdict, floor; yolo
tool-event evidence still carries `policy_version: 2`) on `tool.pre_call` and
`tool.post_call`; a `deny` rule or a flow `deny` settles it as `permission_denied` with `denied_by`.
Every decision is a row of `permission_decisions` in `withnav.db`, with the flow runs and scores
behind it in `flow_trace` (`pending`, then `allowed`,
`denied`, `cancelled` on a stop or new message, `expired` on resume), filed under the session and the
turn. The table keeps the decisions that were made, not a trace of every call: a read inside the
readable roots that no rule looked at (`decide`'s `free_read`), and anything run under yolo, leave no
row at all. A row for a call that ran is written off the call path (`PermissionStore::detach`), so
dispatch never waits on the database; only a question's `pending` row is awaited, because its id is
what the Captain's answer settles. A question becomes a `PermissionRequest` with its reason, `requires_captain` (set unless a rule
`ask` or the flow raised it), the "Always" proposals and `always_label` (for example
`Always (project): bash git push *`; project scope for `bash`, file tools, `fetch` and
`external_directory`, global for the rest).

A call that needs a question is not run: it, and the calls behind it, become
`PendingInteraction::Permission` and the turn yields (`RunOutcome::PermissionRequired`). The runtime
publishes `permission.requested` and the turn ends `yielded`. `POST
/v1/sessions/{id}/permissions/{request_id}` reaches `Service::answer_permission`, which checks the
request id against the runtime's status (a child's request is answered through its parent), then sends
a typed `PermissionAnswer` on a channel of its own (never a `Command`). The runtime publishes
`permission.resolved` and calls `resolve_permission`: Once runs the held call; Always first saves
every proposal in one transaction, then runs it, and is refused when nothing can be saved; Reject
settles the held call and every call behind it with the Captain's message. After an allow, each
sibling goes through the whole decision again, floor included, so a saved rule releases it. Legacy
answers still parse: "allow folder" and "allow configuration for the session" count as Once, `deny`
as Reject. An allowed file tool or search runs on the canonical target the decision resolved
(`ToolContext::binding`), with ordinary file operations, once: WithNav does not bind targets
without following links and does not decide a call again when its target changed after the
decision (ADR 0015: symlink races are out of scope). `write` and `edit` replace the file
atomically (temporary file and rename), so a link put at the target is replaced, not written
through. A stop or a chat message cancels the request; a resume expires every request that has no
`permission.resolved`, settles its calls as interrupted, and marks its decisions `expired`.

**Parallel review of a question** (`session/permission_review.rs`, ADR 0015 amendment 2026-11-25).
`authorize` prepares a `ReviewTicket` (the reviewer's 16 KiB input from the consequence projection,
secrets redacted, and the matching rule id) only for an ordinary question of the built-in
`permission-default` flow's own verdict in a root session whose `permissions.review` is not `off`,
whose current request is not cut, and whose call is not a `skill` (no floor, loop, protected check,
custom-flow ask or failure fallback). Before `permission.requested` is published the runtime binds
the request to its `call_digest` (SHA-256 of tool, arguments and call id) and `turn_id`, both on the
event; then it offers the request to bypass and, through a `ReviewStarter` the service installed on
`RuntimeStatus` (the bus never imports the service), to the review. The review is one tool-free
chat call to the metacognition model (`session/metacognition_client.rs`, shared with the goal
check), 1000 tokens, 60 s, no retry. Every claim goes through the one lock of the permission slot:
`claim_permission_as` (Captain, bypass), `claim_permission_for_review` (also requires no hold and the
same digest and turn) and `hold_permission`; a slot that changes (answer, stop, new message) cancels
the review under `on` (under `shadow` it runs to its end, for the log). An `allow_once` counts only
with a `request_quote` found verbatim in the Captain messages sent (`verify_quote`), else it is
`wait`; a refused answer gives the claim back. With `on`, an `allow_once` claims and sends `PermissionAnswer{AllowOnce, origin:
Metacognition}`; `run_loop` reads the rules again (`decide::Lookup::unchanged_since_question`) and
runs the call (`approved_by: metacognition`) or, if anything changed, decides it again. `wait` and
`unavailable` publish `permission.review`; `hold` on the answer route stops the review (or answers
409 `permission_already_started` after its claim), and a Captain answer after that claim gets the
same 409. With `shadow` nothing is published. Each review writes one line to
`<data dir>/permission-reviews.jsonl` with the Captain's resolution once the request resolves.
`GET /v1/waiting` lists the live pending requests of every session (`RuntimeStatus::waiting_request`).

**Secret request to answer.** `request_secret` (`tools/secret.rs`, never in a child or read-only
registry) is a human call like `ask`: a valid call makes `classify_with` yield
(`PendingInteraction::Ask`, `agent.yield` kind `secret`, `question_call_id` the request id,
`details` = `SecretRequestDetails`); an invalid one is refused by `run_calls` without a decision.
`POST /v1/sessions/{id}/secrets/{request_id}` reaches `Service::submit_secret`
(`session/secrets.rs`), which, under the question gate and only while
`RuntimeStatus::pending_secret` still names that request, stores the value in the service's
`SecretStore` (or not, for a decline) and routes a Captain command whose text is metadata only
(`stored as $NAME …` / `declined by the Captain`) and whose host-only `ContentBlock::SecretAnswer`
becomes `message.received.secret`: the value never enters a command, an event or the transcript.
A settled request takes a value with its `name` (a note is routed when the name is new and no
other question waits). Each actor's `ToolContext.secrets` is the `SecretAccess` of its tree's root
(`Service::secret_owner`): `bash` adds `environment()` to the child's environment; the loop redacts
each dispatched tool result (output and metadata), the model's response and streamed deltas, the
request history, and `push_user`; `Service::send` redacts Captain text before `message.received`.
A root's `session`-long secrets end with `close_session`. MCP servers are service-wide and get none.

**Bypass.** `BypassState {enabled, seq}` is the actor's ephemeral setting, shared with `RuntimeStatus`;
only `Control::Bypass` changes it, after the `session.bypass` event is durable (`commit_acked`), in the
idle and the running select alike. The decision reads it as its control level: a call that no `deny`
rule, floor or loop stops runs with `approved_by: bypass`, without asking a flow. Turning it on, and a
request published just after, claim the waiting request when `pending_bypass_eligible` says it was
raised by a rule `ask` or a flow (never the floor, a loop or a skill validation) and queue an internal
`AllowOnce` of origin `Bypass`, which decides the call again under bypass and settles the pending
decision row; a Captain answer that already holds the claim wins. `Service::set_bypass` applies the root,
then each active child by `parent:<id>`, under `RuntimeStatus::bypass_gate`; `admit_child` holds the
same gate from registration to the child's first prompt and commits the inherited ON before it.
`nav run --yes` is `set_bypass(user:cli)` before the first prompt; any remaining
`permission.requested` ends the run with exit 3.

**Yolo.** `"yolo": true` in the user settings is the lowest of three control levels: yolo (nothing
checked) < bypass < normal. `Settings::yolo` is read at session start into
`EffectiveExecution.yolo` (children inherit their parent's value; a model switch keeps it) and from there into `AgentActor::yolo` and `SessionSummary.yolo`. `run_decided`
checks it right after `preflight`, so no rule, floor or `tool.pre_call` flow is consulted: `run_yolo`
dispatches the call with `approved_by: yolo` (nothing is decided, so `permission_decisions` gets no
row), and no Instinct request is made. Skill validation is skipped too. The role's write scope
(`validate_write_scope`, Cartographe) is authorization and is not checked either. At dispatch the
host sets `DispatchBinding::yolo` (never from arguments) and a `ToolContext` whose writable root is
`/`: file tools are not confined to the session's roots, and `grep`/`glob` do not refuse a sensitive
search root, while still filtering sensitive entries below it and bounding output. What stays is `preflight` (reserved and malformed arguments,
tool availability for the session and role) and cancellation; a call `preflight` refuses still
carries the `approved_by: yolo` evidence, with an error status.

**Agent limits.** An agent's limits are rules with `agent` scope that the Captain adds (ADR 0015);
WithNav seeds none. Tool availability per agent (`tool_allowed_for_role`) and the
Cartographe write scope (`validate_write_scope`) still apply before the decision.

**Keystroke to suggestion (reflex).** The extension asks `withnav/inlineCompletion` without a delay
of its own. `runtime/inline.rs` reads the document and the reflex context, `reflex.rs` waits 150 ms
(`DEBOUNCE_MS`, the only wait) and builds the FIM request, `withnav-provider`'s `fim.rs` calls
Mercury, the answer goes back as ghost text. A newer request supersedes an older one; a stale version is dropped.

**Pause or save to remark or wake (instinct, metacognition).** An idle timer or `didSave` calls
`runtime::evaluate`. Enabled editor flows exclusively handle the document snapshot, prefilters,
instinct questions and ordered decisions. Built-ins preserve the original state and prompts.
Remarks use anchored metacognition; wakes use typed flow notes to the conversation. No enabled
flow means nothing runs. The decision log retains delivery records; flow records own run traces.

**Flow definitions, reload and records.** `flows/host.rs` keeps one store, one runtime and one record
writer per workspace.

- *Reload.* Saving or editing a flow file changes nothing by itself. An explicit reload (the Studio's
  route, or `Host::reload_all` when a validation is revoked) loads the validated definitions and
  raises a private generation number, `<data dir>/flows/reload/<workspace hash>`. Another process
  with the same data directory sees the number before its next evaluation and reloads too. A
  definition not validated at its current content is left out. When a reload fails, the store keeps
  only the built-in flows and reports why.
- *No usable Instinct client.* The runtime still starts: expressions run, a decision fails like a
  provider error and takes the flow's fallback, and the Studio shows a fixed message without provider
  details.
- *Saving.* The Studio validates the definition and its templates before it writes any file. It
  refuses a stale revision, a template name ending in `.toml`, and a change to a template another
  flow uses. Writers of a flow directory take `.flows.lock`; an outside editor does not. Deleting a
  flow removes its `.toml` file and leaves its templates.
- *File access.* On Unix the store and the records open every path component without following links
  and check the owner; the record and reload directories must also be private (0700). The intent
  record is an input only as a regular file of at most 32 KiB.
- *Records.* A background thread writes the captures, scores and health of live runs, so an
  evaluation never waits for that disk write. Its queue holds 32 records: beyond that, a record is
  dropped and counted in `capture_drops`, a counter of the running process only. Shutdown waits at
  most two seconds for the queue. Health covers the last 24 clock hours, not a rolling day.
- *Effects.* The outcomes of several flows on one event are ordered by flow name before their effects
  apply. A note a flow leaves in a conversation keeps its provenance (`source: "flow"`, flow name, run
  id), is never a Captain message, and is labelled untrusted when a compaction summarizes it.

**Chat to cognition.** The extension posts Captain messages to the session server. The bus
sequences them, the runtime task runs `run_agent` with the chosen agent's effective chat model, events stream back over
SSE. A navigator session also feeds the `ConversationFeed`, attached by `NavigatorHooks::started` (`navigator/session_hooks.rs`; a resume replays without announcing old turns): its digest reaches the fast layers'
prompts, and every Captain turn end triggers a `conversation` evaluation on the focused document.
Editor roots have the same root subagent tools as terminal roots. Children have no editor attachment,
do not receive `intent`, and are never registered by `started`. Completion uses the normal durable
outbox and root stream, not the latest-wins navigator wake channel. The digest labels delivered
subagent text as untrusted and never treats it as a Captain turn.

## State on disk

`WITHNAV_CONFIG_DIR` and `WITHNAV_DATA_DIR` override the configuration and data
roots on every platform, for isolated tests and portable setups. When unset,
the platform's normal per-user directory resolution is unchanged.
Empty overrides are also unset. Relative overrides resolve to absolute paths
against the nav process working directory, not a tool's workspace; storage and
the protected floor therefore refer to the same files.

**Bosco's directories.** `bosco` never uses WithNav's: with `--home <dir>` (or
`BOSCO_HOME`) its configuration is `<dir>/config`, its data `<dir>/data` and its personas'
working roots `<dir>/personas/<id>`, otherwise the per-user `bosco` directories
(`~/.config/bosco/config`, `~/.local/share/bosco` on Linux) and `~/.bosco/<id>`. The persona
definitions are nav agent files `<config>/personas/<id>.md` (`dirs.rs`: `personas_dir`, `persona_roots`; an
optional strict `<config>/bosco.json` moves either, absolute paths only, and a definition's
`root` moves one persona's). It refuses a directory equal to, inside or containing WithNav's
configuration or data directory, as resolved with the overrides above, and a persona root that
overlaps Bosco's configuration, data or definitions folder, another root, or lies in a
Git checkout (`AssistantDirs::root_refusal`). The data folder
holds `assistant.db` (conversations), the harness's permission and memory database under its fixed
name `withnav.db` (rules, decisions, validations; Bosco's own file, not WithNav's), secrets,
captures and logs; each conversational persona's conversations are in `<data>/personas/<persona>.db`,
whatever its root, and its sessions work in its root (a conversation is reached in its persona's
root, so moving a root leaves earlier conversations unlisted); only the tool-less profile (`ask`,
mail extraction) works in `<data>/workspace`. Each persona service's skill discovery has
`<personas_dir>/<id>` as its home: the Coordinator's shipped skill is written to
`<personas_dir>/coordinator/.agents/skills`, and the start is refused when any persona would see
another skill.
`<config>/persona-mcp.json` declares how to reach the MCP servers the personas' definitions grant
(plain entries over HTTP without credentials; entries wrapped in `"withnav"` through the
harness's stdio or authenticated HTTP transport, secrets from `{env:}` only); it grants nothing. The models catalogue is `<config>/models.json`, never one
from a workspace, and no global instruction or skill folder under the home directory is read. The
fixed floor protects these two directories in its sessions.

**MCP app documents.** A client that opens an MCP App asks `POST /v1/mcp/{server}/app` (bearer token
required; the server refuses it when it has none) with the app's `ui://` resource or its inline HTML.
`server/mcp_app.rs` parks the document (at most 512 KiB, redacted) under an unguessable token for 60
seconds, at most 32 at a time, and answers `/mcp-app/{token}`. `GET /mcp-app/{token}` is the one route
besides the static files and health that needs no bearer (an iframe cannot send one): it checks the
method and a loopback `Host`, then removes the document, so it loads once. It carries its own
Content-Security-Policy, built from `_meta.ui.csp` (`connectDomains`, `resourceDomains`,
`frameDomains`, `baseUriDomains`, each entry validated as scheme, host and port, never pasted
through): inline scripts and styles run, everything that reaches the network is `'none'` unless
declared, and a `sandbox` directive makes it an opaque origin even outside a client's own iframe.
`vscode-withnav/src/mcpAppPanel.ts` embeds that URL with `sandbox="allow-scripts allow-forms"` and
allows only its origin as `frame-src`; the bridge stays `postMessage` between frame and panel.

**MCP app tool calls.** An app asks its client over that bridge, and the client asks
`POST /v1/mcp/{server}/call` with the session the app was opened from. `session/mcp_app.rs` in the
harness checks the call against the Captain's permission rules as an agent's call of the same tool,
without the permission flow, which judges a call against a request an app does not have. When no rule
settles it, the route answers 409 `mcp_approval_required` with the question; the client asks outside the
app's frame (`webui/src/components/McpAppQuestion.tsx`, `vscode-withnav/src/mcpAppCalls.ts`) and calls again
with the answer. A written `deny` wins over that answer.

MCP declarations live only in the global `config.json` under `mcp`. Connections, restart
counters, tool inventories and bounded stderr tails are memory-only. Environment references
are resolved only for child launch, never saved to configuration, history or events; declared
environment values and their interpolated components are redacted before output truncation
or stderr eviction (including chunk boundaries). Application subscribers exclude rmcp events
even under verbose user filters because dependency diagnostics can include raw wire payloads.
Wire-name collisions are resolved across the ready inventory in server-id/original-name order,
keeping the first and reporting skipped definitions. No workspace MCP
configuration is loaded. HTTP header values are resolved the same way, only to build the
connection's headers (marked sensitive), and each value is redacted like an `env` value. Config changes
require a service restart. New root sessions start with currently ready tools, then refresh their
registries between turns when discovery, a tool-list notification or a connection change alters
the inventory. A held question or permission request defers the refresh. Children keep the inventory
inherited at creation; a new child takes its parent's current inventory.

Clients see the servers' status, never their configuration. `McpManager::status_snapshot` builds
one `{incarnation, revision, servers}` value: redacted, with bounded errors, skipped tools and
stderr tail, and a tool count of 0 unless the server is ready. Each state change bumps a `watch`
channel; `session/mcp.rs` (the service's bridge task) wakes on it, builds one snapshot and
publishes it as the live-only `mcp.status` event to every live session. Changes close together are
sent once, as the latest snapshot. The event is not replayed, so a client reads `GET /v1/mcp` when
its stream connects and keeps the higher revision of one incarnation, whichever arrives first. The
status is the service's; the same change asks root runtimes to reconcile their tools when idle.

WithNav writes the paths below. Some former names are still read, never written: when a workspace
has no `.withnav/`, `.navai/` then `.navigator/` is used in its place, and `NAVAI_*` is a warned
fallback for `WITHNAV_*` (both in `paths.rs`). Nothing moves the per-user configuration and data
files of the former names: the start-up migration was removed on 2026-10-09. The LSP accepts
legacy `navigator/*` requests but emits `withnav/*`; wire readers accept `driver` and writers emit `captain`.
See [ADR 0014](docs/adr/0014-rebrand-withnav.md). Internal names such as
`requires_driver` and `driver_selected_skill` remain technical identifiers, not
user-facing roles.

**Background children.** Admission reserves capacity and snapshots the parent's complete effective
execution configuration and policy. Publication and failed-start cleanup have parent- and
child-scoped ownership records; lifecycle callers wait outside admission, so child deletion cannot
race registration or joining. Child work never takes the lifecycle gate; a child's stop or delete
takes its root's gate (`session/gate.rs`: one gate per conversation tree, plus the shutdown gate). Parent stop marks and
cancels every live member before joining; parent deletion removes stored descendants too.

Terminal `child_links` CAS records a self-contained `completion_outbox` notice and only its winner
releases capacity. A parent's sequencer commits `subagent.done` and the notice's `delivered` marker
together. `bus/runtime/delivery.rs` invokes the service callback at the next turn boundary, after
earlier transcript snapshots have drained. The callback appends bounded untrusted JSON user
messages in notice order. Each message is sequenced as durable `message.received` and its commit
callback atomically saves the transcript, notice's `consumed` marker and event before emission or
the model call. Its payload keeps `{command_id, source, target, mode, content}` with
`source: "subagent"`, plus `child_session_id`, `agent`, `outcome`; watchdog deliveries add
`watchdog: true` and doubt notices include `verdict`. Content is the same bounded untrusted JSON
text stored in the transcript. A crash before emission therefore replays the committed event
without consuming or delivering the message twice. No new event kind is added.
It never injects through navigator commands or changes the Captain task. The runtime's existing
control channel carries delivery wakes: idle parents run immediately, busy parents wait until the
boundary, and pending interactions cannot be answered by a result. Stopped parents have no wake;
resume drains durable notices. Child deletion keeps unconsumed notices and their result text.

Child permission events are mirrored by `PersistingEmitter` onto the parent stream with optional
`child_session_id`; the child's typed interaction remains authoritative. Owner-scoped
answers claim and use the child's existing permission channel. A foreign parent cannot answer,
and child `ask` stays unavailable. Startup terminalizes persisted starting/running children through
the same CAS with reason `restart`, queues their notices, then seeds capacity; no tool is replayed.

**Steering and turn interrupts.** `agent/boundary.rs` exposes the single injection seam, called by
`run_steps` before a provider request once the whole previous tool batch has settled. Runtime
steering (`bus/runtime/steering.rs`) applies queued parent instructions with `Parent` provenance,
using identified operations that reserve interrupt input for its replacement turn. The guidance
queue is in memory and can be lost on a crash; results remain durable in the completion outbox.
then the durable delivery callback consumes eligible mid-turn results. Both precede the request's
budget check. A renewable actor turn token is separate from `session_cancel`: an input interrupt
unwinds the current provider/tool work, pairs interrupted calls with results, records the old
turn's interruption, then renews the token without terminalizing the child. Session stop still
cancels the lifetime token and tears down the tree.

`tools/steer_subagent.rs` is installed only alongside root `task`, never in child or metacognition
registries. `Service::steer_child` validates ownership and active child-link state; it queues input
through the runtime's existing control channel, without taking lifecycle. Explicit child interrupts
settle pending permissions through the existing cancellation and durable mirror path. Parked steer
does not answer any interaction. `child_links.delivery` stores `next_turn`, `steer` or `interrupt`;
the self-contained completion outbox retains it after child deletion. Parent result interrupts
fall back to next-turn delivery for pending human interactions; inbox commands and queued controls
are checked before completion-only wakes. `subagent.spawned` and `subagent.done` payloads include
`delivery`; no new event kind is introduced.

**Root watchdog.** `session/subagents/root_watchdog.rs` reuses the child clock, evidence, judge and
consecutive-failure rule. The service installs one task per root runtime. It skips idle and human
waits, checks the turn generation again after each model await, and submits a safe-boundary stop or
doubt hold through `WatchdogPark`. A local mockable `ProgressReviewer` performs one tool-free
metacognition call; `review_session` reads the ledger (`LEDGER_READ_DEADLINE`, 10 s, cancelled with
the supervisor) and runs the review in what is left of the 60-second `REVIEW_DEADLINE`, and logs
whether the ledger was attached. Undecidable reviews ask the Captain. Its `ReviewRequest`
carries the active session goal (else the last Captain message, `RuntimeStatus::watchdog_goal`)
and the session ledger, folded from the stored events by `session/ledger.rs` through the
`RuntimeStatus::session_id` the runtime records; `ReviewRequest::user_content` keeps the message
within `REVIEW_INPUT_BYTES` (16 KiB) by cutting the last tool result, then the call, then the digest
(`ledger::digest_within`), then the goal; each cut is strictly shorter and the loop is capped. The answer's optional `reason` is read apart from the decision,
sanitized, logged, and attached to the stop notice or the held evidence. Notices reuse
`command.result`; the runtime emits typed `agent.yield` at the final safe-boundary check after
awaited delivery, snapshots settled tools and ends the paused turn. Hold identity is a session
incarnation plus unique hold id. Continue consumes the matching token atomically and sequences
resolution; restart/stop expires it. A Captain message supersedes it and records interruption;
autonomous inputs cannot release it or renew a parked budget. No new event kind is added.
The typed boundary result carries the settled transcript on every watchdog exit and keeps the
remaining steps. Interrupt-delivery checks revalidate the hold after awaiting notice eligibility.
Recovery installs an awaiting-fresh-Captain gate; neither delivery wakes nor delegated provenance
can clear it. Deferred controls accepted in a paused turn receive operation-correlated cancellation.
Captain admission events never clear the recovered gate. The runtime commits the consumed Captain
transcript and a `command.result` checkpoint marker atomically through the existing acknowledged
transcript/event transaction before releasing the gate. Recovery reads that marker, not admission;
an admitted but unconsumed correction therefore requires fresh input after another crash. Accepted
interrupt guidance on a budget-parked child stays queued and is claimed once by authorized Continue
before its first resumed provider request; the guidance itself never renews the budget.
Progress parking filters autonomous-only batches before policy pinning. A Captain batch pins its
role before validating selected skills; held-only or refused batches release that pin without
changing the interaction claim, progress generation, goal or recovery gate. Only applied commands
supersede a watchdog hold and commit fresh input. `consume_turn` starts activity and the watchdog
after that validation, using the updated Captain task, before transcript-persisting turn delivery.
Root `alt+c`
uses the existing Continue route with the root as both owner and target, which cannot answer asks
or permissions. Root turns are unbounded unless `WITHNAV_MAX_STEPS` is set; unavailable instinct
or disabled supervision installs a visible renewable 500-step fallback cap. Children keep their
50-step budget. The root supervisor starts only after publication; runtime exit cancels and joins
it outside admission and registry locks.

**Child watchdog.** `session/subagents/watchdog.rs` owns the monotonic clock seam and progress evidence/question/verdict conversion, using
`withnav-provider`'s `systemone.rs::DecisionModel` for the decision model,
bounded evidence, separate `subagent_progress` System One choice and consecutive-failure rule.
`supervisor.rs` owns one service task per published child, cancelled by lifetime stop or terminal
completion. It sleeps a full configured interval between checks, never replays missed ticks,
skips parked/idle children and awaits Instinct outside lifecycle/admission. `bus/runtime/progress.rs`
records only observable text, call/result and step activity; thinking is never evidence.
`subagents/facts.rs` folds the stored `tool.pre_call` / `tool.post_call` events of the watched
session (child or root) into the counts the model is told WithNav computed: `repeat_streak` (the same
call with the same result), `failures_unanswered`, `read_only_streak`, `minutes_since_progress`
(progress is a successful `write`/`edit`, a passing command or a failing call whose error changed,
read on the watchdog's clock through `ProgressClock`) and the exit status of the last 8 calls, plus
those 8 calls as `untrusted_attempts`. A `tool.pre_call` with no `tool.post_call` yet is
`in_flight` (counted, and listed with `elapsed_secs` from the check that first saw it), not a
failure. Each watched session keeps one `Facts`, which fetches only the events after the last
`seq` it folded (`replay(after)`, cancelled with the session) instead of replaying the whole
session every tick. `judge_progress_with` sends the counts and asks two more yes-probability
questions beside the verdict, `same_strategy` and `progress`. A `stuck` verdict stands only when
there are counts to read, the counts show a loop (`repeat_streak` at least 2, `failures_unanswered`
above 0, no progress since the previous check: facts can prevent a stop, never cause one),
repetition is at least `REPEAT_MIN` and progress at most `PROGRESS_MAX`; otherwise it is `doubt`.
A stuck verdict missing either extra answer is invalid. An unreadable store or a root without a
session id sends `"computed_counts":"unjudged"` and no attempts, never zeros, and its stuck verdict
is `doubt`. The root review reads the same counts through `ReviewRequest::with_counts`.

`outcomes.rs` puts every verdict except the first failed check in the existing durable outbox.
The parent's sequencer emits `subagent.watchdog`; only doubt notices need transcript consumption
and a parent wake. Doubt is an ephemeral `RuntimeStatus.watchdog` hold at the existing safe boundary:
no further provider request until resumed; the complete tool batch still settles. The boundary
wait respects the renewable turn token as well as session stop. Stuck and model stop claim the
terminal reason, cancel and join under child-scoped operation ownership, then commit the terminal
child CAS and bounded partial text before releasing capacity, without taking lifecycle.
`tools/decide_subagent.rs` is installed beside root `task` only;
`decision.rs` enforces owner and watchdog-doubt state, never answers permissions or budgets.
The existing owner continue endpoint also resumes doubt. Recovery terminalizes unfinished links
as before; no supervision state is restored. The event catalog (`bus/event.rs`,
`EVENT_KIND_COUNT`) has 28 kinds; `permission.review` is the latest, and every client ignores a
kind it does not know.

| Path | What | Written by |
| --- | --- | --- |
| `~/.config/withnav/models.json`, `auth.json`, `config.json` | model catalogue, provider keys, assignments and client settings | the Captain/importer (catalogue), `nav auth` (keys), TUI (client settings, not assignments) |
| `~/.config/withnav/navigator/pipeline.toml`, `prompts/*.md` | historical custom pipeline, converted once to global flows | the Captain |
| `~/.config/withnav/agents/*.md` | user agent definitions | the Captain |
| `<workspace>/.withnav/pipeline.toml`, `prompts/*.md` | historical custom pipeline, converted once to workspace flows | the Captain |
| `<workspace>/.withnav/intent.md` | intent, plan, decisions | the cognition and the Captain |
| `<workspace>/.withnav/agents/*.md` | project agent definitions | the Captain |
| `~/.agents/AGENTS.md`, `~/.agents/rules.md`, `~/.agents/skills/` | user rules and skills included in agent sessions | the Captain |
| `~/.local/share/withnav/withnav.db`, `withnav.jsonl`, `tui.log`, `model-catalog/` | conversations, decision log, TUI log and cached provider model lists | `session/store.rs`, `navigator/log.rs`, `app/tui.rs`, `withnav-provider`'s `catalog.rs` |
| `~/.local/share/withnav/goal-checks.jsonl` | the completion checks of session goals, one line per check or skip, with whether a goal-watch note was sent | `session/goal_check.rs` |
| `~/.local/share/withnav/flows/runs/<workspace hash>/` `runs.jsonl`, `scores.jsonl`, `health.json` | flow run captures (7 days, 1000 records); one score line per live run (90 days, 16 MiB: ids, model, flow digest, projection version, answers, actions; no state, input or argument); 24 hours of per-flow counters, refusals and timeouts apart | `flows/records.rs` (`Records`, written by its capture thread) |
| `~/.local/share/withnav/instinct-calls.jsonl` | the Instinct calls of the watchdogs and the compaction judge, one line per call: caller, session, model, state size and SHA-256 (never the state), question names, answers, latency, error kind | `layers/recorded.rs` |
| `withnav.db` tables `permission_rules`, `permission_decisions`, `validations` | permission rules (revoked, never deleted), the history of the permission decisions that were made — not of undecided calls (arguments redacted and bounded), skill and flow validations bound to a content hash | `permission/` (the agent loop, `nav permissions`, the Studio and flow store) |
| `withnav.db` tables `memory_items`, `memory_versions`, `projects`, `project_aliases`, `memory_groups`, `project_groups`, `session_projects`, `membership_changes` | the memory register: items with every dated version (triggers refuse to update or delete a version, except for `forget_source`, which erases the quote and the link of a deleted conversation, and `erase`, which drops an item with its versions and refuses any that was ever outside the assistant's own scopes, `assistant-…`), projects and their aliases (canonical git common dir or folder), groups (retired, never deleted), the session↔project and project↔group links, and the append-only history of their changes | `memory/` (`MemoryStore`) |
| `~/.config/withnav/flows/`, `<workspace>/.withnav/flows/` | global and workspace flow definitions; they load only once validated at their current content | the Captain, the Studio |
| `~/.config/withnav/config.json` key `mcp` | stdio and HTTP MCP server declarations | the Captain |
| `~/.local/share/withnav/withnav.db.owner.lock` | the owner lock: held by the one `nav serve` for its whole life, never deleted; its identity follows the database's real path, so a symlinked data dir finds the same owner | `server/owner.rs` (`OwnerLock`) |
| `~/.local/share/withnav/server/owner.json`, `server.log` | the owner's protocol, build, instance, pid, loopback port, token, config dir and models path, mode 0600 (directory 0700, owner-checked, refused not repaired); written after the listener is bound and removed at clean exit, only by the lock holder; the detached owner's log | `server/owner.rs` (`Record`), `app/serve.rs` |
| `~/.local/share/withnav/credentials/secrets.json` | workspace-scoped secrets with a timed availability, in plain text, mode 0600 (directory 0700), each with its expiry; removed when empty | `secrets/` (`Service::submit_secret`, expiry, revocation) |

Data and config paths come from `paths.rs` and `withnav-provider`'s `dirs.rs` (`config_dir`,
`data_dir`, with `auth::default_config_dir`).

The permission redesign (ADR 0015) replaced `grants.json`, `skill-grants.json` and `flows-trust.json`
with the tables above. Their content is not imported, and nothing reads or writes those files any more.

A catalogue or assignments written before 0.5 are not converted: that migration is manual.
History without provable saved model identity remains readable but read-only, with resume disabled; it is never silently rebound. Existing session ids are preserved.

## Selection and wire ownership

Catalogue names are
`<gateway>/<upstream_id>`; `ModelName` splits only the first slash and retains the rest verbatim.
`models.json` contains capabilities/API/limits/variants, never assignments. `config.json` owns
`layers`, `agents` and `default_agent` (`build` when absent), with assignments taking precedence
over Markdown `model:` headers. See [the examples](models.example.json) and
[assignment example](config.example.json).

Reflex = one FIM model (editor only), instinct = one System One model, metacognition = one chat
model (prefers `low`, otherwise model default). Cognition runs agents, not a singleton model.
Missing/unknown/API-incompatible lower layers are disabled with reasons and existing conservative
fallbacks: no suggestions, the permission flow applying the rules (no rule asks the Captain),
renewable 500-step supervision cap when instinct is unavailable. Invalid nondefault agent models warn and fall back to the default agent.
An unknown/nonprimary default agent or one without a usable chat model prevents server/LSP startup.

Root selection resolves the `(session, agent)` override, then the agent assignment, then the
default agent's model. Children with an assignment use it; unassigned children inherit the
parent's effective model and variant. `/model` without a variant takes the target model default.
`/variant` distinguishes named, `off` and `inherit`: the latter removes the local variant choice.
Switching agents or resuming restores that agent's durable override, never mutates global config,
and never applies a deferred selection to a different agent. `/new [agent]` starts without old
session overrides. Editor context adds prompt/intent/feed independently of the chosen agent.

| Route | Response/request contract |
| --- | --- |
| `GET /v1/models?workspace=...` | `models` entries: `name`, `gateway`, `provider_group`, `upstream_id`, API, capabilities, variants/default and existing limit/diagnostic fields; top-level `default_agent` |
| `GET /v1/agents?workspace=...&session_id=...` | `default_agent`, all definitions with `id`, description, mode, `assignment`, `effective`, optional `override`, warning; without session id omit override; an unassigned child without parent context has null choices and `inherits_parent: true` |
| `GET /v1/layers?workspace=...` | exactly reflex/instinct/metacognition entries: `layer`, `status` (`usable` or `disabled`), `model`, `variant`, `gateway`, `upstream_id`, `api`, `reason` and optional `variant_diagnostic`; usable validates assignment/API, not future network access |
| `GET /v1/sessions/{id}/ledger` | the session ledger (`withnav-client-api`'s `ledger.rs`): `through_seq`, `turns{count,last}`, `files_touched`, `commands`, `repeated_failures`, `last_turn_text`, `open_questions`, `compactions`, `goal` (`{revision, objective, criteria, status}` or null), `goal_check` (the last published goal check of the goal's revision, absent when none); folded on every read from the stored events, so a stopped session and a child have one; an unknown id is the same 404 as `/context` |
| `/v1/memory`, `/v1/memory/{id}`, `/v1/memory/{id}/{action}` | Captain memory items and versions, with expected-version writes and confirmation for scope widening; DTOs in `withnav-client-api/src/memory.rs` |
| `/v1/projects`, `/v1/groups`, `/v1/projects/{id}/group-answer`, `/v1/projects/{id}/groups/{group}`, `/v1/sessions/{id}/project`, `/v1/memory/needs-you` | Project and group inventory, membership controls, and pending scope proposals; see the [memory register](book/src/memory.md) for methods and bodies |
| `POST /v1/sessions` | `workspace`, optional `editor` (default false), `agent` (default agent), `model`/`variant` overrides; variant-only allowed; response `session_id`; resume uses workspace + resume only and rejects conflicting selection fields |

Catalogue `name` and active `model` are canonical identities; internal provider `model` remains
the upstream id. `provider_group` is the first upstream-id segment, or gateway when unslashed.
Summaries expose no endpoint URL, headers or credentials. Assignment/effective selections include
`source` (`config`, `header`, `default_agent`, `parent`, `override`) and `variant_source` (those
plus `model_default`, `layer_preference`). Override JSON permits optional model: omitted variant
inherits, null is off, a string names a variant. Session summaries/lists retain tree/state fields
and add editor/agent/model/variant/source/variant_source/gateway/upstream_id/current_seq; only
summaries may include the overrides map. Archives expose `read_only` and `resume_disabled_reason`.

`model.changed.previous` and `.new` carry agent/model/gateway/upstream_id/variant/source/
variant_source; reason is `model`, `variant` or `agent`. Bounds/revision/context stay outside those
identities and operation correlation is preserved. `session.agent_changed` is secondary, not a
separate authoritative selection. Context snapshots and `last_usage` expose canonical model,
gateway and upstream_id (usage retains its own identity and step string). Bare `/model` reports
agent/model/variant/source/models; bare `/variant` reports agent/model/variant/offered/variant_source.
`/model TARGET` returns changed/applies/selection or deferred accepted/applies after_turn/agent/model;
`/agent ID` returns changed/previous/agent/selection. All retain operation_id/name/ok/data/error.

Selection commits save agent, model resolution, variant, reasoning floor and per-agent
overrides together with the ordered durable selection events in one acknowledged transaction.
`EffectiveAgentSelection` carries the applied identity; optional `SelectionCheckpoint` in
`session/store.rs` stages transcript and compaction checkpoint for installation only if that
selection transaction succeeds. Publish/install only after commit; a failed write leaves the
previous coherent selection intact. The runtime safe-boundary queue is reused, not a second
control path. Destination prompt, tools and skills are measured without installing the destination
role on the live actor. Compaction for a selection change is staged, not independently saved;
the checkpoint and selection succeed or fail together.

Clients consume these server choices, group models by gateway then upstream `provider_group`, and show layer and agent
sources rather than deriving assignments themselves. The settings screens and the flow Studio have
their own routes (`server/settings.rs`, `server/flows.rs`), outside this contract.

## Where new code goes

- A session operation both `nav` and the bosco serve (parsing a session request, building its
  command, mapping a `Service` result to its body, streaming events) goes in
  `crates/withnav-session-http`, as a function over `&Service` returning `Result<Body,
  ServerError>`. The handler that resolves the session, applies the host's guard and maps the error
  stays in the host: `src/server/routes.rs` (nav's frozen `{"error"}` bodies) or
  `crates/assistant/src/web/conversations.rs` (problems, the persona's own workspace only). nav's bytes
  are pinned by `tests/server_session_pins.rs` and the `error_response` test in
  `src/server/routes.rs`.

- Chat UI shared by nav web and Bosco's page goes in `webui/src`, exported from
  `webui/src/chat.ts`, and talks to the server only through the `SessionClient` it is given; a
  product-only action (nav's bypass, secrets, commands) stays in that product's wrapper
  (`session/useChat.ts` for nav). Never copy webui code into `crates/assistant/web`.

- The personas are the roster's (`Roster::personas`): the four built-in ones (`Persona` variants,
  their files written from `assets/personas` when absent) and every other `<id>.md` the owner
  added (`Persona::Custom`, id checked by `Persona::custom`). Anything iterating personas reads the
  roster, never `CONVERSATIONAL` (the built-ins alone); the Coordinator's privileges are checked
  with `Persona::is_coordinator`. An added persona is served as soon as its file is written.

- What an update brings to a built-in persona (new tools, a new role) is
  `crates/assistant/src/persona_update.rs`; `<config>/persona-defaults.json` keeps the shipped tools
  already seen. A release that changes a shipped definition adds the former text to
  `assets/personas/earlier` and to `personas::shipped_earlier`.
- A conversational persona's definition is its `.md` file, read by `personas.rs`
  (`Roster`, native tool groups); the owner's web editor (`crates/assistant/src/persona_editor.rs`,
  routes in `web/persona_definition.rs`) writes that file and installs the result through
  `PersonaHost`'s shared state: `LiveRoster` for the gates and
  `withnav_harness::session::Service::replace_composition` for its sessions. Nothing the owner
  changes waits for a restart: `HostCore::put_in_service` stages the persona's MCP servers beside
  those in service (`McpManager::stage`/`install`: unchanged connections kept, a change that does
  not start leaves the former one, a replaced one closed once nothing holds its tools), and an open
  root session takes the composition up when its next message arrives while nothing is pending
  (`bus/runtime/recompose.rs`, `session/recompose.rs`), keeping its history and a model it chose. A
  moved root carries its conversations with it (`Service::move_workspace`). The map of served
  personas (`HostCore::running`) is a leaf lock. What only a start reads (public address, trusted proxies) is applied by `restart.rs` (`/api/v1/admin/restart`): the server stops
  and the process runs its own command again, under the same process id.
  An MCP server granted whole (`mcp_servers`) is admitted with `ToolScope::add_configured`, bounded
  by `ToolCeiling::OnlyWithServers` and checked by the gate through `PersonaGrants::whole_servers`;
  a server granted by name keeps exact names. What declared servers offer is read for the owner
  by the editor's own `McpManager` (`McpManager::offered_tools`), never given to a session.

- Who may read a persona's conversations is `HostComposition::only_model` (nav leaves it `None`).
  A new harness feature that sends conversation text to a model must honour it, and the persona's
  page must list it (`crates/assistant/src/persona_readers.rs`). Every model request of a persona
  passes the gate of its client cache (`withnav_provider`'s `ClientCache::gated`), so build no
  other cache for one. Text handed to another persona is refused by `Engine::refused_handover`, a
  workflow step by `other_reader` (`assistant-engine`'s `store/definitions`), for the run's persona
  and for every persona that called it.
- Bosco's engine state lives in `assistant-engine` (sole writer of `engine.db`);
  `crates/assistant` composes the web host, pairing and the harness host. See the
  [Bosco README](crates/assistant/README.md). SQL stays in `assistant-engine`'s `store/`: a
  new web read is a store projection (`store/views.rs` for tasks and cards,
  `store/workflow_views.rs` for workflows and runs) behind an `Engine` method returning an
  `assistant-api` body, then one row in the host's route table (`crates/assistant/src/web/mod.rs`).
  A write is a public `Engine` method too (`Engine::create_task`, `Engine::finish_task_as_owner`
  in `engine/tasks.rs`; `Engine::propose_workflow`, `Engine::answer_card` in
  `engine/definitions.rs`, over `store/definitions/`), whose caller names the authenticated actor; a model reaches one only
  through a tool of `crates/assistant/src/engine_tools.rs`, granted by exact name to its persona
  (the task board's two tools to any persona, the others to the Coordinator alone; each persona
  service's `EngineHooks` records that persona as the creator).
  A workflow is installed only by the owner's approval of its proposal card, which activates the
  exact numbered version the card binds in the transaction that records the answer.
  Demo-home data, including the demonstration workflows and the event that runs them, is written
  only by `assistant_engine::demo` (`seed-demo`); it is not the production install path. Runs are
  executed by `workers/drive.rs` (claim, steps, checkpoint with the step's task, finish), only
  for events admitted from the demonstration source and only when asked: `Engine::drain_runs`
  at `serve` start and after `Engine::submit_demo_invoice` (`engine/runs.rs`, the synthetic
  `demo.invoice@1` kind of `demo/invoices.rs`). A new step executor goes in the driver's
  `execute`, its static checks in `assistant-core`'s validator, and its admission in
  `store/definitions/`'s supported steps.

- What the owner sends on Telegram that is not text is `telegram/media.rs`: images go to the
  conversation's attachment store with the page's limits, albums are gathered into one message, the
  rest is answered with what is not read. A download address holds the bot token: none of its
  errors is logged or shown.
- A permission request answered by buttons on Telegram is `telegram/approvals.rs`: `ask_owner`
  takes a card and a place and yields the owner's press, once; a request from another source goes
  through it. The cards live in memory. Whether Always may answer is
  `web/conversations.rs::always_may_answer`, shared with the page.

- A setting of Bosco the owner edits from the page is read and written by the code that
  reads it at start, never by a second parser: `settings.rs` (`config/telegram.json`,
  `config/bosco.json`), `admin.rs` (models), `web/mcp.rs` (`persona-mcp.json`),
  `telegram/admin.rs` (Telegram set-up). Each write carries the revision of what the page read, is
  atomic, keeps the fields the page does not show and leaves alone a file the start would refuse.
  A secret goes to the vault and never comes back in an answer. The route is an Owner row of
  `web/mod.rs`; the screen goes in `crates/assistant/web/src/engine/admin/`.

- The owner's time zone is one setting (`timezone`, `Engine::owner_zone`): anything that decides
  what a day is, or shows a time, uses it, on the page through `engine/owner-zone.ts`. A schedule
  keeps the zone written in its definition. Zone arithmetic is `assistant-core`'s `time/zone.rs`.

- Creating, pausing, renaming and deleting a persona: `persona_lifecycle.rs` over the engine's
  `engine/persona.rs`; `persona_erase.rs` is the only code that removes a persona's files. A pause
  holds what the persona would start; a deletion is agreed to on an exact list, the persona's
  service is closed and its data erased at once; one cut short is finished by the next start
  (`docs/adr/0036-persona-lifecycle.md`).

- `store/cancel.rs` is the only code that ends a run early: the owner's cancellation of one run, and
  the retirement of its workflow. A run somebody executes is asked to stop, never ended under it.

- Retiring a workflow and bringing it back: `store/retire.rs`. The confirmation's sentences and the
  action are built from the same facts. A retired workflow (`disabled`) starts nothing, but its
  admitted runs finish: an execution check excludes `invalid`, never requires `enabled`.

- Backups: `backup.rs` writes one (command, page and night alike), `auto_backup.rs` decides when and
  rotates its own (`docs/adr/0040-automatic-backups.md`). A restored home is settled by
  `store/restored.rs` before any worker starts: anything new that acts by itself must be stopped
  there too, or a restore repeats what the source home already did.

- Extensions: the format is `assistant-core::extension` (manifest, inputs, rights in words, schema steps)
  and only grows; versions, cards and approvals are the engine's (`store/extensions.rs`,
  `engine/extensions.rs`), their data and calls the host's (`crates/assistant/src/extensions/`: `data.rs`
  one SQLite file, `files.rs` its copies, `call.rs` one call, `real.rs` what a call or a trial may reach and
  `reach.rs` the requests, `given.rs` the owner's files, `handover.rs` a file that is no text handed to an MCP tool (Bosco reads no format), `check.rs` and `story.rs` the checks and the tests,
  `proposal.rs` and `total.rs` a draft's card, `changes.rs` what an answer does to the data, read by
  comparing two files, `approval.rs` what follows an answer, `aside.rs` the data set aside and its return, `tools.rs` the
  Coordinator's tools). An approval crosses the two through
  `ports/extensions.rs`: the host prepares the next data file on a copy, the host
  writes down what it will do (`approval::Unfinished`), the engine records the answer, the host puts the file
  in place, and finishes that at the next use or start if it was stopped. A new function
  for programs goes in `call.rs` and in `assistant-n1-worker`'s `call.rs`; a new thing in the manifest
  goes in `manifest.rs` with its sentence in `rights.rs`; both go in the authoring skill, whose example is
  a test. What writes an extension's data takes its locks and commits through `Data::commit`, so that a
  backup sees one moment.
- A page of its own (`html = "page.html"`, a view of the bar): checked in `assistant-core`
  `extension/page.rs` (nothing loaded from outside, with the line), served once per address under its
  own policy by `crates/assistant/src/extensions/page.rs` with the helper it talks through, framed
  `sandbox="allow-scripts"` by `web/src/extensions/page.tsx`, which gives it the view's `data` and
  falls back to the display. It only reads. A page that loops freezes the whole tab where the frame
  shares its process (Firefox, seen 2026-12-25: it offers to stop the page, and Bosco then falls back), and
  the next opening after a kill shows the display; a bare
  connection (a navigation, a preconnect) and WebRTC cannot be forbidden, which the card says.
  nav's MCP Apps (`src/server/mcp_app.rs`) keep their own store: their policy and permissions differ.

- MCP tools in a persona's step: `mcp:<server>/<tool>` in `agent.tools`
  (`persona_tools::agent_step_mcp`). The approved version is the consent; the persona's grant is read at
  each call, a written `deny` or `ask` rule or a protected target refuses, and the refusal is a result the
  model reads. The call goes through `Service::call_mcp_consented`, recorded like any call of the step, so
  an interrupted one is never repeated.
- A start by hand (`store/hand_start.rs`) is an event of the workflow's own clock under an id no occurrence
  has, so the schedule neither counts it nor moves; its limits are checked in the admission's transaction.
- A persona step's `result` is read by `workers/answer.rs`; the turn asks again through the call observer.
- A drain drives up to four runs at once (`workers/drive.rs`); a workflow keeps one at a time, in order.
  At start, the claims the database held when it was opened are taken back at once: it is locked to one
  process.
- A workflow on an extension: a `tool` step whose server is `extension:<id>` (`assistant-core`
  `extension/workflow.rs`: the manifest's `workflow = "read"|"write"`, the refusal of any outside reach,
  and `fit`, whether a step still matches). The host runs it (`extensions/workflows.rs`) with no outside
  at all; a write keeps the engine's effect name in the same transaction, so a step made again after a
  stop writes nothing more. The engine asks `PersonaTools::unfit` before a run and before each call, and
  ends a run that no longer fits without counting it against the workflow.
- A button that acts outside: `press.rs` is one press, `acting.rs` the gate every request that acts
  goes through (`Act::leave`: one per press, the owner's agreement to the exact content or his standing
  word, then a record in `engine.db` before it leaves; `Act::came` records what came of it). The record
  and the standing words are the engine's (`store/extension_actions.rs`, migration 36), outside the
  extension's data, which is in one transaction during the call and can be brought back to an earlier
  day. Questions are held in memory. An approval of a version and a restored home forget the standing
  words. A new way of acting outside passes through `Act::leave`. A request of the extension’s own (`send`) is declared in `assistant-core` `extension/act.rs`, checked in `call.rs` and sent by `reach::send`, which follows no redirection and tries nothing again. What a server answers a request that carried a secret passes through `veil.rs` before a program sees it: a new way of reading with secrets passes through it too. The record of a press that left is never pruned; its content is.

- Rendez-vous of an extension: `[meetings.<name>]` (`assistant-core::extension::meeting`: hour, the two
  functions, the model step and its closed form). The clock is the missions': the transaction that records
  an approval writes one mission per rendez-vous (`mission_meeting`, migration 35), so claim, coalescing of
  missed hours, pause and the task of each firing are not written twice. A run is
  `extensions/meetings.rs`: `before`, at most one model step through the engine's `PersonaAgents` port (the
  same tool-free turn as a workflow's `agent` step, asked once more when the answer is malformed),
  `after`. Where a run stands and what waits for it are
  in the extension's own file (`_bosco_meeting`, `_bosco_collected`), written in the transaction of the
  program's rows; a collection leaves only when `after` published it with a model that answered, or with
  none declared; until then it is offered again at the next scheduled run. At most fourteen wait, then the
  oldest goes and the page says so. A run is
  tied to the version and the installation (`_bosco_install`) it began with: another one in service ends it
  without `after`. It has one deadline from its start, within the firing's lease, and a change of the owner's zone moves the deadlines
  in the transaction that keeps it.
- A message of a rendez-vous (`message = true`; `after` returns `{"message": {title, text}}`): kept in the
  extension's file (`_bosco_message`; `_bosco_said`, the identities: words and collections published) in
  the publication's transaction, both Bosco's records that data brought back does not roll back, then handed to
  `engine.db` (`extension_message`, migration 37) under its key, again after a stop. The page reads it with
  the reminders' notices; `telegram/messages.rs` sends it, marked before it leaves, within the hourly budget
  of the automatic messages (never its last place) and 2 per extension, outside the quiet hours; the claim
  checks again that it is unread, not silenced, of the version in service and not paused. `extension_silenced` outlives versions.
- A new home starts with the Coordinator: `persona_lifecycle::begin_new_home`, called by `serve`
  before the engine opens, sets the other built-ins apart with the marker a deletion leaves. A test
  that builds a host itself keeps the four.

- A page of the owner's own beside Bosco's screens (an extension's, or another kind later) is an entry
  of `useOwnPages` (`crates/assistant/web/src/engine/pages.tsx`), the one list the bar of applications
  reads. That bar (`web/src/apps/`: `model.ts` arranges, `client.ts` talks to the host) is kept by the host
  in `data/apps.json` and `data/apps-seen.json` (`crates/assistant/src/apps.rs`); its badges are
  `extensions/news.rs`. The icons and colours are closed sets (`assistant-core` `extension/look.rs`,
  drawn by `web/src/apps/looks.tsx`).

- What the engine erases: `store/retention.rs`, the detail of finished runs only. A table that
  holds a run's content must be added to it, and to the rows its ADR says are kept
  (`docs/adr/0035-run-retention.md`).

- An `ask` step offers fixed `options` or `choose`s one item of a list the run computed
  (`workers/choose.rs`: 20 items at most, never cut; items and what is shown of them are frozen in
  the card's request, and the item later steps read comes from there).
- The rights approved workflow versions hold live in `store/grants.rs` (read, withdrawn and
  brought back there only); the "Always" rules live in the harness's permission database.
  `web/rights.rs` shows both.

- A workflow's `tool` step reaches MCP servers and the granted native tools through
  `persona_tools.rs`, on a written `allow` rule only, since nobody is there to answer. A `fetch`
  listed in an `agent` step needs no rule for a public address: the approved version is the consent. A `fetch`
  nobody watches is judged at every hop on the address it connects to
  (`withnav-harness`'s `tools/fetch/destination.rs`): a private address needs a rule naming that
  host. Text that came from outside keeps its mark through `assistant-core`'s
  `definitions/origin.rs` (`docs/adr/0037-workflow-native-tools-and-text.md`).

- Information shown to the owner as data is a display: its shapes are `assistant-api`'s
  `display.rs`; `assistant-core`'s `display/` reads one an author made (`read`, with the bounds in
  `limits` and what a drawing may hold in `drawing.rs`), makes one of any JSON value (`of_data`),
  writes its Telegram text (`text`) and gives an author its schema (`schema`). The page draws it with
  one component, `crates/assistant/web/src/display/display.tsx`, wherever it stands. A new field goes
  in all of them. `values.json` holds the figures and dates both sides must write alike. Data of a run is never read as a display: it stays inside the page's `Observed` mark, drawn with `literal`, and Telegram's quotation (`literal_text`).

- A drawn answer: `crates/assistant/src/displays/tool.rs` holds the persona's two tools,
  `displays/mod.rs` reads a turn back from its conversation's events and says how it can be kept,
  `displays/reads.rs` is the one place that decides which answers may fill a figure and what may be
  read again without the owner, and
  `displays/refresh.rs` reads or asks again. Figures taken from a read go through
  `assistant-core`'s `display/from.rs`, which computes nothing. The kept ones are `assistant-engine`'s
  (`engine/displays.rs`, `store/displays.rs`). Whether an MCP tool only reads, and its fingerprint,
  come from the harness's `AdmittedMcpTool`. One asked again on a rhythm is a mission, never a
  scheduler of its own. Who gave a block is written by `origin`, in `words.rs` and in the page's
  `values.ts`, on the same cases of `values.json`. On the page, `display/display.tsx`'s `AnswerView`
  signs an answer,
  `engine/drawn.tsx` puts it in the thread, `engine/kept-views.tsx` shows a kept one, and
  `engine/pages.tsx` holds the one list of the owner's own pages the bar of applications reads: whatever
  adds a page joins `useOwnPages`.

- A card's sentences come from `assistant-engine`'s `engine/workflows.rs` and `engine/reading.rs`
  (what a definition does, without an expression) and from the page's `engine/card-abilities.tsx`
  (what it may do). A card folds the exact definition and its long explanations. A new kind of step gets its line in both, which `card-reading.test.tsx` and `workflows.rs` check in every place a step can stand; what the page cannot read is the `alert` part of each request in `engine/cards.tsx`.

- What the owner attaches to a conversation: images follow nav's attachment store, other files go
  to the persona's folder unopened (`persona_files.rs`, `web/conversation_attachments.rs`). The
  search across personas (`web/conversation_search.rs`) asks each service's own store
  (`session/store/search.rs`).

- What Bosco knows of its owner: `crates/assistant/src/persona_memory.rs` over WithNav's
  `memory::MemoryStore`, whoever wrote it (the owner, a persona's `memory_remember`, the learning).
  Its `Audience` is the scope: every persona (`Session("assistant-shared")`), one
  (`assistant-persona:<id>`), and a place for one mini-app (`assistant-app:<id>`) nothing uses yet.
  Routes in `web/persona_memory.rs` (one persona) and `web/known.rs` (all of it, one conversation's
  lessons, the switches). `HostCore::composition` appends the bounded `<owner_memory>` block to the
  contract when the definition's `memory:` and the global switch (`settings::MemorySettings`) are on;
  every change refreshes the services' compositions for their next sessions. It never enters a
  permission decision.

- What a finished conversation teaches: `learning.rs` (when one is read, held, kept, tried again),
  `learning/reading.rs` (what the model is given and asked, what the host accepts),
  `learning/model.rs` (the one call, on `layers.learning` or the persona's model) and
  `learning/ledger.rs` (how far each conversation was read, what the calls cost, the current fault:
  `learning_*` tables of `withnav.db`). Only the owner's typed messages teach; a new kind of event is
  a source only if `reading::said` says so. It writes through `PersonaMemory::learn` alone. All that
  is written of the owner is written under one lock, `HostCore::memory_writes`, which says what may be
  awaited under it; a look takes it before each write and checks again there (`Look::hold`) the
  settings, that the conversation exists and is not being deleted, and what the ledger holds. A
  conversation is deleted by `PersonaMemory::delete_conversation` alone, which notes it first;
  `finish_erasing` ends what a stop cut short, at the head of each look. Erasing ends with
  `Ledger::wipe`.

- A persona's `bash` and `fetch` (`personas::OUTSIDE_TOOLS`, groups `shell` and `web`, by name
  only) are the harness's own tools: `grants.rs` lets them through only with the owner present,
  where nav's permission flow decides unchanged; the owner's answer route accepts Allow once or
  Reject for their cards, and `PersonaHooks` replaces an installed `bash` with
  `tools::bash::BashWithEnv` over `mcp::config::base_env()` so a command never inherits
  Bosco's credentials. Shipped skills per persona (`persona_host::shipped_skills`,
  `python` with `bash`) are synced at start and on each definition save.

- The Coordinator's introspection tools (`personas_list`, `models_list`, `mcp_servers`) live in
  `crates/assistant/src/introspection.rs`: installed by the Coordinator service's `PersonaHooks`,
  they read `HostCore` through a weak reference filled once the host is built, and reuse the
  editor's model precedence and MCP catalogue, the services' MCP status and
  `withnav_session_http::catalog::list_models`. A new question about the host is a field there,
  never a second store.

- `persona_delegate` (`crates/assistant/src/delegation.rs`, group `delegation`) is installed next
  to them. It starts a session in the target persona's own service (`create_session_as`, as a
  conversation the owner opens), marks it unattended in that persona's `grants::Confinement`
  before the first turn (the gate then refuses the outside tools, engine writes, questions to
  the owner and delegation there), sends the goal with nav's `parent:agent` source and waits with
  `host::send_and_wait`. A turn that yields on a card is stopped (`close_session`), never
  answered. The task is the engine's: `Engine::start_delegated_task` and `close_delegated_task`
  (`assistant-engine/src/engine/delegation.rs`, store in `store/kanban/delegation.rs`) take the
  kanban's own transitions, fenced by the target session's lock.

- `agent_delegate` (`crates/assistant/src/agent_work.rs`, ADR 0048) entrusts a work to a declared
  outside agent: no group grants it, the Coordinator's header `agents: [id]` does, read live
  (`persona_host::LiveRoster`). `Engine::start_agent_task` writes the task, its lock and its
  `task_agent` row (migration 40) in one transaction, one running work per agent; the run renews
  the lock while it lives (`renew_task_lock`) and ends with `close_agent_task`. The store never
  starts or reopens a task that has a `task_agent` row. An agent's permission questions live in
  memory with the run (`agent_asks.rs`) and take one answer, from `web/agent_asks.rs` or from the
  card of `telegram/approvals.rs`, both showing the call as `shown_call` writes it.

- Passive timers live in `assistant-engine`: `store/timers.rs` (one transaction per creation,
  cancellation, firing and acknowledgement; migration 14 `timer.sql`), `engine/timers.rs`
  (`Engine::create_timer`, `fire_due_timers`, and `run_timers`, the worker `web/serve.rs` spawns
  on the engine's clock). Owner routes are `crates/assistant/src/web/timers.rs`; the persona tools
  are engine tools (`timers_read`, `timer_create`, `timer_cancel`) whose creator and conversation
  come from the session's hook. A firing writes a notice only: no command, no model call, no event
  in a conversation.

- Scheduled missions: `assistant-engine` stores them (migration 15 `mission.sql`,
  `store/missions.rs`, `engine/missions.rs`; timing shared with timers through
  `engine::timers::schedule`). `Engine::claim_due_mission` advances a due mission and creates its
  task (the owner's, category `mission`) already running under a `mission:<task>` delegation
  lock, in one transaction; `crates/assistant/src/missions.rs` runs the turn with the delegation's
  `open_turn`/`run_turn` and closes the task with `close_delegated_task`. Its loop
  (`PersonaHost::run_missions`) is spawned by `web/serve.rs` after the interrupted delegations are
  failed, waiting on the engine's clock (`Engine::wait_for_missions`). The Coordinator's
  `mission_draft` and `missions_read` (`crates/assistant/src/mission_tools.rs`, group `missions`)
  only call `Engine::check_mission` and `Engine::missions`: the owner's route alone creates one.

- Settings from a conversation: the Coordinator's `settings_read` and `settings_draft`
  (`crates/assistant/src/settings_tools.rs`, group `settings`, the owner's own conversations only)
  read six documents (settings, time zone, conversations, retention, backups, memory), listing
  every value that may leave, and check changes with the saves' own validation, writing nothing.
  The page's sheet (`web/src/engine/settings-drafts.tsx`) saves by the Administration routes at
  the revision the draft was made on.

- MCP servers from a conversation: the Coordinator's `mcp_draft` (`crates/assistant/src/mcp_sheet.rs`,
  group `connections`) writes nothing and refuses anything that reads as a token; that file also
  holds what a token may be and how its secret is named. The page's sheet
  (`web/src/engine/mcp-drafts.tsx`) posts to `web/mcp_install.rs`: `mcp-test` connects once
  (`withnav_harness::mcp::probe`), `mcp-install` saves secret, declaration and grants, journalled by
  `mcp_journal.rs` so a refusal or a stop part way is taken back (at once, or at the next start).

- Images in conversations: the bytes live in the `attachments` table of `withnav.db`
  (`session/attachments.rs`: magic-byte and header check, size and side limits, per-session quota,
  `resolve_command_images` for admission, `SessionLoader` for requests), never in the transcript or
  events, which carry `ImageRef` (`withnav-client-api`'s `attachment.rs`) only. Upload and download
  routes live in `server/routes.rs`; admission fills the metadata by `(session, id)` in
  `Service::send` before anything is sequenced. Per request, `agent/images.rs` plans which images are
  sent and which become placeholders (model without `images`, request budget), the session's loader
  fetches the bytes into the request-only `ChatRequest.images`, and `withnav-provider`'s `openai.rs`
  serializes them as `image_url` parts. The transcript is never changed by that projection.
  Tools return pictures in `ToolResult.images` (bytes, never serialized); `execute_call` in
  `agent/loop.rs` stores them through `AttachmentLoader::store` before `PostCall`, so events and
  `ChatMessage::Tool` carry references only. A tool message cannot hold an image part on the
  chat-completions wire, so `openai.rs` sends one request-only user message after the tool batch,
  opened by `TOOL_IMAGES_PREFACE`. SVG is rasterized in `session/attachments/svg.rs` with every
  external reference refused.

- MCP configuration and environment isolation belong in `mcp/config.rs`; transport supervision
  and bounded paginated discovery in `mcp/connection.rs`; naming, schema hygiene and result
  conversion in `mcp/tool.rs`; a server's resources, as the two added tools `list_resources` and
  `read_resource` (`McpTool` with a `Kind` other than `Call`, after the server's own tools so a
  server tool keeps its name), in `mcp/resource.rs`; a server's prompts in `mcp/prompt.rs`, run as
  Captain commands by `session/prompt_command.rs` (listed by `GET /v1/commands` after the
  built-ins; the result is the Captain's message with an `<mcp_prompt>` block that
  `agent/captain_messages.rs` never counts as the Captain's words). The session service owns one manager and `session/actor.rs`
  installs its ready snapshot before role/tool filtering. Shutdown joins supervision tasks and
  kills child process groups. MCP adds no event kind in the stdio delivery.
  A server's `tools/list_changed` makes `mcp/connection.rs` reread its list; `session/mcp.rs`
  then asks every root session's runtime to refresh (`bus/runtime/mcp_tools.rs`), which reconciles
  the session's `InstalledTools` (`mcp/mod.rs`: an already held name wins over a later claimant)
  with the manager's current inventory only when no turn runs and nothing is held, and publishes a
  `command.result` named `mcp_tools` listing what was added, removed or refused. Children are
  created from their parent's current tools and never refreshed.

- Workspace visibility belongs in `session/store.rs` (`hidden_workspaces`, canonical paths, cleared on session creation); its bearer-protected HTTP actions and canonical workspace matching live in `server/web.rs`. Workspace deletion uses `Service::delete`, never direct SQL session deletion.

- Settings HTTP edits live in `server/settings.rs`: shared `settings::update` locks a stable sidecar
  across snapshot read, revision comparison, mutation and atomic save. `server/settings/editor.rs` owns
  editable keys, defaults and scalar validation; `assignments.rs` checks proposed model
  API and offered variants without runtime fallback. Unknown config keys and siblings survive.
  `restart` means after WithNav restarts (conservative for layers). `new_sessions` means next use:
  new sessions, model/agent switches or newly started subagents; running turns keep their values.
  `live` means the changing client applies it at once; other open clients on their next start.

- Canonical identity parsing belongs in `withnav-provider`'s `model_name.rs` (`ModelName`), assignment and
  default-agent validation in `crates/withnav-harness/src/assignments.rs` (`provider::assignments`), and shared lower-layer
  construction in `crates/withnav-harness/src/layers.rs` (`provider::layers`). Do not put these policies in clients or duplicate them in navigator bootstrap.
  Typed assignment access belongs in `settings.rs`; unknown unrelated config keys must survive saves.
- Durable per-agent overrides and selection staging belong in `session/store.rs`
  (`EffectiveAgentSelection`, optional `SelectionCheckpoint`), with service/runtime callbacks
  applying the transaction contract above.
  Wire source fields belong with selection summaries/events, never in provider credentials.
- A chat model's context window (models.json, else the provider's model list, cached in
  `<data dir>/model-catalog/`): `withnav-provider`'s `catalog.rs` (`resolve_chat`); the session service calls it
  before building an actor and refuses a model with no window. The result is saved in
  `sessions.model_resolution` (`session/store.rs`, versioned JSON, no credentials): a resume reads it
  back instead of resolving again, so what the provider's list reported stays for a live or resumed
  conversation; changed gateway/upstream/API identity is `ServerError::ModelIdentityChanged`, never a
  silent move. What `models.json` sets for the same model (images, window, input, output and message
  limits) is read again at a resume, before its budget is judged (`resolve_for_spawn`), and at each turn
  start (`Service::reread_settings`, called by
  `refresh_settings` in `bus/runtime/model.rs`; no watcher, no provider call): a held call that goes on
  keeps its turn's settings, a subagent those of the turn that started it, a smaller window goes
  through the turn's compaction, one with no room for input ends the turn in error.
  The metacognition resolves through the same function in `navigator/bootstrap.rs`.
  The fetch is single-flight per endpoint, bounded (3 s, 2 MB, 10 000 entries), never follows a
  cross-origin redirect (`ClientCache::get_same_origin`) and keeps stale values on failure; `GET /v1/models`
  (`server/routes.rs`) reports the window source, staleness and discrepancy of each model.
- The context budget (what the next request weighs, and how much of the window it may fill):
  `agent/context.rs`. `estimate` is the one place that sizes a request, by category; `Budget::compute`
  is the one place that applies the window, output reserve, input limit and margin; `ContextTracker`
  owns the snapshot and its revision. `AgentActor::context_breakdown` feeds it, `run_agent` reports
  `AgentEvent::ContextEstimated` after each response and each step's tool results, and the runtime
  (`bus/runtime.rs`) records the provider's usage per step, updates the tracker held in
  `RuntimeStatus` and publishes the live-only `context.updated`. Readers go through
  `Service::context` (`GET /v1/sessions/{id}/context`, `/context`), never the actor. Compaction asks
  `ContextLimits::from_resolution` and `Budget::compute` for the budget and compares the estimate
  against `input_budget`; a client shows the server's estimate and never re-derives it.
- What a session did, as facts (turns, files changed, shell commands and their exit code, repeated
  failures, the last answer, open questions): `session/ledger.rs`. `fold` is a pure function of the
  stored events (`HistoryStore::replay`, the same events a stream replay serves), so the ledger has
  no table, no live state and no model call; `digest` renders it in at most 16 KiB for a bounded
  model call, sections in a fixed priority order, each item on its own `- ` line so untrusted text
  cannot open or close a section. The bounds and the wire type live in `withnav-client-api`'s
  `ledger.rs`; readers go through `Service::ledger` (`GET /v1/sessions/{id}/ledger`). The one fact
  that is not about what the agent did is `goal_check`, the last published goal check, for clients
  only (see the shadow completion check below).
- The session goal (what the Captain recorded as done, `/goal`): `session/goal.rs` parses and
  bounds the command and publishes one durable `goal.updated` (the whole goal) or `goal.cleared`
  under the tree's lifecycle gate; nothing else writes it and no tool reaches it. The current goal
  is the fold of those events, `GoalLog` in `withnav-client-api`'s `goal.rs`, used by the ledger,
  by a resume (`HistoryStore::goal_events`) and by the live state: `RuntimeStatus::goal`, shared
  with the actor like `bypass`, applied only after the event is stored. While it is active,
  `AgentActor::goal_message` is a request component (`Components::goal`): `run_loop` inserts it as
  the last system message before the history, compaction and the context estimate count it
  (`Breakdown::goal`, omitted from the wire when zero), and a summary never replaces it. Child
  sessions refuse commands, so they never have a goal.
- The shadow completion check (does the ledger support each goal criterion?):
  `session/goal_check.rs`. The service starts one watcher per root session (none for a child, none
  without a usable metacognition layer), subscribed to the live events like `session/flows.rs`.
  On a `turn.end` that did not yield, with `RuntimeStatus::goal` active and holding a criterion,
  it spawns one check off the turn's path. One `Service::ledger` fold gives both the goal
  (a different revision is `goal_changed`, no call) and the `digest`, which `goal_check/input.rs`
  shapes line by line to `MAX_INPUT_BYTES` (16 KiB) with the instructions: the goal at most half
  (whole criteria, the rest named as omitted), then the agent's last turn text dropped before
  files and commands. One tool-free chat call to the metacognition model follows
  (`MAX_OUTPUT_TOKENS` 1000, the layer's variant, `CHECK_DEADLINE` 60 s, no retry, cancelled with
  the session). The answer is read against what was sent: a status for a criterion not sent is
  dropped, and `supported` stands only on a quote of a command or file-change line sent. Each
  claim also carries an `invented` judgment ("Does the claim report having run a command, or having
  obtained a result, that the evidence here does not record?"); a JSON `true` makes it
  `contradicted` with `INVENTED_REASON` as its evidence, but only when the claim's `kind` is
  `command` or `file` (the only things the ledger records; `other`, an unknown kind or none never
  reads the flag) and `Input::complete` says the digest held every command and file change of the
  ledger (nothing cut by the byte bound, no list at its cap): otherwise the claim stays
  `unverified`. A quoted line outranks the flag. The outcomes
  `timeout`, `malformed` and `skipped_rate` are separate values of `Outcome` in the log line.
  `GoalChecks` (one field of `Service`, by session id so a resume keeps the rate) holds one check
  in flight per session and `MAX_CHECKS_PER_WINDOW` (10) starts per `RATE_WINDOW` (one hour). Every
  check or skip is one line of `<data dir>/goal-checks.jsonl` (`paths::goal_check_log`), a rate
  skip once per window. With `goal_watch.notes` off (the default, `Settings::goal_watch_notes`,
  read at each check) nothing reaches the agent. A finished `ok` check, whatever that setting
  says, is published once to the session's clients as a `command.result` named `goal_check`
  (the pattern of `flow_notice`, no event kind of its own; `goal_check.rs` `publish`, data a
  `withnav-client-api` `GoalCheck`: revision, turn id, `statuses`, `claims`, `note_sent`, `note`),
  before its log line is written; a skipped, timed-out, malformed or outdated check and a stopped
  session publish nothing, and quotes then the note are dropped from a result that would pass the
  16 KiB `command.result` bound. The same call reads at most five completion claims of the last
  turn text (`input::parse_claims`): `supported` or `contradicted` stands only on a quote of a
  command or file-change line that was sent, the rule of the criteria, otherwise `unverified`.
  `ledger::fold` keeps the last such result in `SessionLedger::goal_check` for the goal's current
  revision only (revisions only grow, so a result of an older one is dropped), and `ledger::digest`
  never renders it: a check must not read its own earlier verdict as evidence. On, a finished `ok`
  check passes its findings (`goal_check/note.rs`: every `contradicted`, plus every `not_checked`
  when the turn ended `done`) as one note of at most `MAX_NOTE_CHARS` (2000) built from the
  statuses alone, criterion and evidence text through `ledger::one_line` with angle brackets
  replaced so a quote cannot close the wrapper, to `RuntimeStatus::queue_flow_note_report` with
  `wake = false` (provenance `FlowSource::Flow`, flow `goal-watch`, run id the turn id): it waits
  in the steering queue for the next boundary and starts nothing. `GoalChecks::noted` keeps, per
  session and for its current goal revision only, the finding sets already sent, so one set is
  noted once per revision. The log line carries `note_sent` and, when false, `note_skipped`
  (`setting_off`; `nothing_to_report` when the check ran without a finding; `check_skipped` for
  an in-flight or rate skip, where no check ran; `duplicate`; `delivery_refused`, the findings
  then left unmarked so a later check sends them). The note always names its first finding in
  full: a const assertion in `note.rs` keeps the widest first clause within the bound. A watcher whose
  event stream the bus drops logs a warning. `Service::install_goal_check_test` (test-support)
  replaces its clock and deadline.
- Compaction (a summary standing for the start of a long conversation): `agent/compaction.rs` plans
  it (pure: the protected tail, which old tool outputs become markers, the boundary `through_message`,
  sized with `context::estimate`), `agent/compaction/summary.rs` builds and validates the summary
  request and `prepare` returns a `Checkpoint` against a requested destination budget without saving
  anything. The runtime (`bus/runtime/compact.rs`) is the only caller: `/compact` reaches it through
  `RuntimeStatus::request_compact`, between turns or deferred to the end of a running one, and
  `AgentActor::commit_compaction` persists through the saver the session service supplied
  (`HistoryStore::save_checkpoint`: transcript and the nullable versioned `sessions.checkpoint`
  column in one transaction), then installs. `AgentActor::effective_history` and
  `context_breakdown` are what `run_agent` sends and what the gauge measures. A resume validates the
  stored checkpoint against the transcript and fails clearly when it does not fit. The durable
  `context.compacted` notice (with `reason`: `manual`, `automatic` or `switch`; absent in an old
  event) is explanatory; the stored checkpoint is the recovery source.
- Automatic compaction: before every provider request `run_agent` compares the estimate of the next
  request (`context_breakdown`) with `AgentActor::input_budget`, which the runtime sets at each turn
  start, and at that safe boundary (every tool result of the last step is in, nothing pending)
  returns `RunOutcome::NeedsCompaction { steps_left }` instead of sending. The runtime
  (`compact_when_full` in `bus/runtime.rs`, `compact::run_automatic`) summarizes with the session's
  own model and variant and installs through the same commit path as `/compact`, then `continue_run`
  carries the SAME turn on with `steps_left`: no `turn.end`, no step reset. The plan tries `Aim::Fit`
  below ~0.7 B, then B, and only then `Aim::FitMidTurn`, which gives up the recent-turns protection
  and keeps just the latest exchange so a single long turn can summarize its own earlier steps. A
  plan that cannot fit costs no provider call; the turn then ends with a `compaction` error that
  says `/compact` cannot help and to use a larger window. A selection change uses
  `bus/runtime/model.rs::compact_for_target`: the old model summarizes for the destination's
  budget, role prompt, tools, skills and reasoning projection. The resulting checkpoint stays
  staged until the selection transaction commits. Failure or cancellation before commit leaves
  both the old selection and old checkpoint intact; resume restores the committed pair.
- Model switching (`/model <gateway/id>` inside a conversation): `bus/runtime/model.rs`, run like
  `/compact` through the same control channel (`RuntimeStatus::request_model_switch`), between turns
  or after the running turn, from one ordered queue of deferred controls (`bus/runtime/deferred.rs`;
  adjacent compactions are one). The session service supplies the `ModelSwitch` callbacks
  (`session/service/resolve.rs`: the target resolved like a new session, its default variant;
  `HistoryStore::commit_agent_selection_cancellable`: the selection, overrides, optional
  `SelectionCheckpoint` and ordered events), so the bus never imports the service or the store.
  `Sequencer::commit_batch_acked` sequences the batch, waits for the store's acknowledgement,
  then emits it; a failed write emits nothing and returns the reserved sequence numbers.
  `SelectedModel` (model identity, resolution, revision, variant, offer) is one value behind one
  lock. The commit callback installs the coherent selection, runtime variant and context tracker
  before emission. Selection switching refuses `/agent`, `/variant`, `/compact` and another
  switch while one prepares. The event batch includes any `context.compacted` notice, then
  `model.changed`, then the secondary `session.agent_changed` on an agent change.
  Only after that acknowledgement does the
  runtime swap the actor's provider, model, variant and limits. `AgentActor::reasoning_floor`
  (restored on resume) keeps the earlier reasoning out of the request projection unless the resolved
  identity is the same; the fit check measures that destination projection (`context_breakdown_at`).
- Anything that must not show a secret's value goes through `secrets::SecretAccess`
  (`redact_in_place`, `redact_json`, `redact_message`), reached from `ToolContext.secrets`; a new
  process the agent starts gets `SecretAccess::environment()`. A value travels only in
  `SecretSubmission` (whose `Debug` hides it), from the client to `session/secrets.rs`.
- A file Bosco replaces for its owner alone goes through `crates/assistant/src/private_file.rs`
  (`write_private`, `write_atomically`, `replace_unchanged`); its header says which failure each
  one reports.
- A helper you need probably exists. Look first in: `withnav-provider`'s `client.rs` (any HTTP call to a
  model) and `config.rs` (`load_models`), `navigator/log.rs` (`excerpt`, `new_ulid_string`),
  `bus/event.rs` (`now_rfc3339`), `navigator/lsp/uri.rs`, `navigator/document.rs` (diffs and
  numbered excerpts), `tools/mod.rs` (`validate_path`).
- A decision model is exposed by `withnav-provider`'s `systemone.rs::DecisionModel` (implemented by
  `SystemOneClient`). Compaction pruning (`agent/compaction/prune.rs`) and both watchdogs use
  this same seam; questions and answer interpretation stay with the caller. Each of them wraps
  its model in `layers/recorded.rs::Recorded`, which writes one line per call to
  `<data dir>/instinct-calls.jsonl` (`paths::instinct_call_log`); a new Instinct caller outside
  flows wraps its model the same way. The standalone `instinct-flow` crate remains independent and
  owns its own protocol client.
- An append-only JSON-lines log beside the database (`goal-checks.jsonl`, `instinct-calls.jsonl`)
  writes through `jsonl::append`, which creates the directory and never lets a write failure reach
  the session.
- A new wire family (another provider API, such as a native Anthropic client) goes in
  `crates/withnav-provider/`, next to `fim.rs` and `systemone.rs`, with its wire-golden test in that
  crate's `tests/`; it never imports the root. Which layer or agent uses it is decided in the
  harness (`assignments.rs`, `layers.rs`), not in the crate.
- Reasoning a provider wants back unchanged (signed thinking, encrypted reasoning) goes in the
  assistant message's `opaque` field (`withnav-provider`'s `opaque.rs`, ADR 0016): the adapter
  returns it in `ChatTurn.opaque`, `agent/prompt.rs::assistant_history_message` stamps the
  producer (wire, endpoint, model), and `opaque::retain_for` is the only replay rule, applied in
  `compaction::project_reasoning` and again in `ModelClient::chat_turn`. A new wire marks its
  kinds in `opaque::sendable` and writes them in its own serializer. Opaque data never goes into
  an event, a summary or a client type. Chat Completions captures OpenRouter's `reasoning_details`
  (`reasoning_details.rs`): one item per assembled entry (grouped by `index`, `text`/`summary`
  fragments concatenated, a later chunk at the same index adds its `signature`), kind
  `reasoning_details`, written back as `"reasoning_details": [...]` on the assistant message for the
  same producer. Entries in `format: openai-responses-v1` are captured under kind
  `reasoning_details.openai-responses-v1`, which no wire sends until replaying them is verified.
- A new model call goes through `ModelClient`. A new navigator layer seam goes in `ports.rs`, with
  its adapter in `models.rs` and its fake in `tests/common/navigator.rs`.
- `nav run` exit status mapping lives in `app.rs`: 0 complete, 1 error, 2 yielded, 3 permission
  required, 130 interrupted.
- A new trigger record field goes in `PendingTrigger`; nothing else writes trigger records.
- Tunable editor behaviour goes in `crates/withnav-harness/src/flows/builtin/` or custom flow TOML/templates, not in a second evaluator.
- Permission policy goes in `crates/withnav-harness/src/permission/`: a new fixed check in `floor.rs`, a new step of the
  order in `decide.rs` (a pure function: it reads rules and asks `PermissionFlows`, it runs nothing
  and writes nothing), a new table or query in `store.rs`, `rules.rs`, `decisions.rs` or
  `validation.rs`. The agent loop reaches it only through `agent/authorize.rs`. A judgement a
  Captain may want to tune goes in the permission flow (`crates/withnav-harness/src/flows/builtin/permission-default.toml`),
  not in Rust. Never add a per-tool bypass: an unknown tool called by an agent, MCP included, is
  decided like any other.
- What a session remembers goes through `crates/withnav-harness/src/memory/` (`MemoryStore`): a change to an item is a
  new version written with the expected current version, never an `UPDATE` of its text; a move
  that lets more projects read something returns `WideningRequiresConfirmation` unless the
  Captain confirmed it. The register imports nothing of `permission/`, `flows/` or `agent/`, and
  its text never enters the permission input: memory informs, it never authorizes.
- A new MCP capability goes in `crates/withnav-harness/src/mcp/`; its tools reach the agent as ordinary registry tools named
  `mcp__<server>__<tool>`, so permissions, events and the context budget need no MCP-specific code.
- Historical `pipeline.toml` parsing belongs only in `crates/withnav-harness/src/flows/migrate/legacy.rs`; it has no runtime engine.
- One process owns `withnav.db`: `nav serve` (`app/serve.rs`). It takes the owner lock
  (`server/owner.rs`, retried 1 s against a client's probe, never deleted) before it opens anything,
  refuses while a pre-owner WithNav still holds a `.instances` lock (`session/instance.rs`), binds
  `127.0.0.1`, publishes the record, and stops on `POST /v1/shutdown` (409 while a turn runs unless
  `force`), SIGINT/SIGTERM, or when its lock file disappears. A new command never opens the database
  or starts a server of its own: it calls `app/connect.rs` (`ensure_server` starts the owner
  detached and waits; `find_server` only looks), which checks the record, proves the owner with
  `GET /v1/hello` (HMAC of a fresh nonce with the token, `owner::hello_proof`) before sending the
  token, and refuses a different protocol, build, config dir or `--models`
  ([ADR 0041](docs/adr/0041-one-server-per-data-directory.md)). Anything the CLI reads or
  changes in the database is a route (`server/permissions.rs` for `nav permissions`).
- Route policy is one middleware in `server/routes.rs`: exact loopback `Host`, no foreign or
  `null` `Origin`, the public list (health, hello, pair exchange, web assets, MCP app load), the
  owner-only list, and the owner token or a browser credential elsewhere.
- An editor connection is `GET /v1/lsp` (`server/lsp_route.rs`): owner token, the workspace in
  `x-withnav-workspace`, preflight before `101`, then `navigator::bootstrap::serve_connection`
  over the upgraded stream with the owner's flow host and the shared `bootstrap::Shared`
  (feeds, client cache, tracked connections joined at shutdown). `nav lsp` (`app/lsp.rs`) is only
  the stdio bridge to it. Which conversation an editor shows comes from its
  `withnav/conversation` notification, bound through the incarnation-checked feed API.
- Local loopback health checks and workspace resolution for clients are in `app/embedded.rs`.
- A workspace's git state is read by `workspace/git.rs`, for any caller; the server must not import `withnav-tui`.
- `crates/withnav-tui` is a server client: HTTP + SSE only, through `withnav-client`. It shares the wire types of `withnav-client-api` and never depends on the root package: anything it needs from the machine is a method of `TuiHost`. A type that must be on the wire goes in `withnav-client-api`; per-conversation state derived from events goes in `withnav-client-state`.
- A seam an integration test needs to pause, fail or observe a session flow goes in
  `session/test_points.rs` (`TestPoints`, one field of `Service`): a park point is a `ParkPoint`
  variant consumed with `self.test_points.park(..).await`, a failure is a `take_*` flag. It compiles
  only under the `test-support` feature (or `cfg(test)`); without it every helper is a no-op, so
  release builds carry none of it. A test file that arms one starts with
  `#![cfg(feature = "test-support")]`. Never gate a test seam on `debug_assertions`.
- Tests use `tests/common/`: `server.rs` (configs, servers, sessions, messages), `sse.rs` (scripted
  chat streams), `navigator.rs` (the in-memory LSP client and one scripted fake per model seam). Do
  not copy a harness into a new test file.
- Text that reaches the model besides the history (rules, the skills catalog) is a separate component
  built in `agent/prompt.rs` from a snapshot the session service loads at create and resume; it is
  never appended to the transcript or to the role prompt. Rules discovery lives in
  `agent/instructions.rs`, skills discovery in `agent/skills.rs`; give both the home through
  `RulesRoots`, never read `~` in a test.
- A place the model may read, without granting it any write (the skill roots), goes in
  `ToolContext.readable_roots`, not in `writable_roots`. That only keeps `write` and `edit` out: a
  project skill inside the workspace is writable like any workspace file, and `bash` is unsandboxed. The `skill` tool is registered per session (`AgentActor::set_skills`),
  never in a direct Phase-1 registry.
- The role prompt of the primary agent reaches the model through `AgentActor::role_message`, composed
  with editor-context instructions when attached; the turn reads a snapshot of the selected agent when it starts
  (`RuntimeStatus.selection`), so a tool dispatch can read the agent of its turn from `actor.role`.
  Agent files are discovered with `AgentRoots` (give it the home, never read `~` in a test).
- Theme colours have no single source: each client holds its own copy, edited by hand. They are
  `webui/src/theme/theme.css` (nav web), `crates/withnav-tui/src/theme.rs` (terminal) and
  `crates/assistant/web/src/styles/themes.css` (Bosco, with some text colours changed for more
  contrast). The extension follows the VS Code theme. The brand is drawn in
  `docs/design/WithNav Brand.dc.html`, with the logo files beside it in `docs/design/logo/`.
- Keep a production file under ~600 lines. Past that, split by responsibility, not by size.
- Comments name the domain reason and dated evidence; never a ticket or plan id.
