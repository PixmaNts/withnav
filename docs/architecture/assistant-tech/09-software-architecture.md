# Technical specification 9: software architecture

Status: **Draft**, 2026-12-07, not reviewed yet. Product specification:
[assistant-engine.md](../assistant-engine.md) (section 12, row "Software architecture": WithNav
behaviour unchanged, N2 outside the engine process; Annex A). Codebase map:
[ARCHITECTURE.md](../../../ARCHITECTURE.md). Decision records: [ADR 0017](../../adr/0017-assistant-generic-engine.md),
[ADR 0018](../../adr/0018-assistant-sqlite-storage.md).

Scope: which crates and processes the engine is made of, what each may depend on, how the
assistant reuses the shared WithNav harness (`crates/withnav-harness`), and which checks prove
that none of it changes WithNav. What each component does is specified in zooms 1 to 8 and 10;
this chapter only says where it lives and what it may touch.

Labels used below: **(default)** is a routine technical choice made here, revisable without the
owner; **(assumption)** is something read in the code or another chapter that must be confirmed at
implementation; **(depends on zoom N)** names a choice another chapter owns; **(pending)** waits for
an owner decision (section 10).

## 1. Principles

1. **WithNav does not know the assistant exists.** No WithNav crate depends on an assistant crate;
   the harness changes only through additive seams that are off in WithNav's composition
   (section 5).
2. **Dependencies are proven by the build graph, not by convention.** Each boundary below has a
   check that fails CI (section 11).
3. **Pure logic has no I/O dependency.** Definitions, expressions, state machines and the guard's
   decision are testable without a database, a runtime or a model.
4. **The engine does not depend on the harness.** It talks to persona sessions and models through
   ports (traits) the host implements, so engine tests never compile the harness and a harness
   change cannot break engine logic.
5. **Code that runs untrusted input lives in its own process**, with the smallest dependency set
   that can do its job: N1 workers, the sandbox launcher, N2 extensions.

## 2. Crates

```mermaid
flowchart TB
    subgraph WN["WithNav (unchanged)"]
        root["withnav (root)<br/>nav binary"]
        tui["withnav-tui, withnav-client,<br/>withnav-client-state"]
    end
    subgraph SHARED["Shared"]
        harness["withnav-harness"]
        provider["withnav-provider"]
        capi["withnav-client-api"]
        iflow["instinct-flow"]
    end
    subgraph AS["Assistant"]
        host["assistant<br/>host binary"]
        engine["assistant-engine"]
        core["assistant-core"]
        api["assistant-api"]
        n1["assistant-n1-worker<br/>binary"]
        launcher["assistant-launcher<br/>binary, Linux"]
    end

    root --> tui --> capi
    root --> harness --> provider --> capi
    harness --> iflow
    host --> harness
    host --> engine --> core --> api
    host --> core
    host --> api
    n1 --> api
    launcher --> api
```

| Crate | Owns | May depend on | Never depends on |
| --- | --- | --- | --- |
| `assistant-api` (new) | wire contracts, data only: the input envelope and acknowledgement bodies (zoom 7), web API request, response and stream bodies (zoom 10), the N1 worker frames (zoom 5), the extension protocol frames and manifest types (zoom 8), the launcher's spawn request; the Python SDK of N2 extensions and the golden protocol frames it shares with the Rust side | `serde`, `serde_json`, `time`, `ulid`, `thiserror` | `tokio`, `reqwest`, `rusqlite`, `axum`, any other workspace crate |
| `assistant-core` (new) | pure domain: definition documents, canonical JSON and hash, JSON Schema validation, lexical scope and the other validation rules, diff by step id and rights delta (zoom 3); the N0 parser, checker and evaluator, the `dates` module (zoom 5); state transition functions of runs, tasks, cards and effects (zooms 1, 4); effect classes; the guard's decision over a rights snapshot and the fixed floor (zoom 6); schedule arithmetic, catch-up and daylight-saving rules; secret masking over a set of values (zoom 6, 6.3) | `assistant-api`, `serde_json`, `jiff`, `sha2`, a JSON Schema validator, `similar` | `tokio`, `rusqlite`, `reqwest`, `axum`, `withnav-harness`, `withnav` |
| `assistant-engine` (new) | the runtime: `store/` (schema, migrations, the writer thread, read connections, backups; zoom 2), admission (zoom 7), workers, checkpoints and effect records (zoom 1), the guard transaction and permits (zoom 6), the kanban and dispatcher (zoom 4), the scheduler, simulation (zoom 3), the vault, the N1 worker pool client (zoom 5), the extension broker and egress client (zoom 8), the change log behind the web stream, the persona-facing tool operations and their schemas; the ports of section 4 | `assistant-core`, `assistant-api`, `rusqlite`, `tokio`, `reqwest` (egress), an authenticated-encryption crate | `withnav-harness`, `withnav`, `axum` |
| `assistant` (existing, becomes the host) | the `assistant` binary and the composition root: persona services over the harness and the adapters of the engine's ports (section 5), the web server and embedded web app, the Telegram gateway, the Thunderbird connector, model adapters (Jev decision model, chat models), the CLI (`serve`, the offline `settings`, `health`) | the three crates above, `withnav-harness`, `instinct-flow`, `axum`, `reqwest` | `withnav` |
| `assistant-n1-worker` (new) | the N1 worker binary: reads one frame, runs `transform(input, now)` under the runtime's limits, writes one frame (zoom 5) | `assistant-api`, the pinned N1 runtime | everything else: no `tokio`, `rusqlite`, `reqwest`, engine or harness |
| `assistant-launcher` (new) | the sandbox launcher service of zoom 8 (5.2): accepts a bundle hash and a profile on its Unix socket, builds the sandbox, hands back the pipes | `assistant-api`, `nix` and the Linux isolation crates it needs | `rusqlite`, `reqwest`, engine, harness; it runs no command line it receives |

- **Why the engine is one crate, with the store as a module.** Admission, checkpoints, the guard
  and commit 1 are single transactions (zooms 1, 2, 6); a store crate would need an interface as
  wide as the engine itself. Instead, only `store/` may name `rusqlite`: the engine's
  `clippy.toml` disallows `rusqlite` types and the `store` module alone allows them, so CI's
  `clippy -D warnings` refuses SQL anywhere else **(default)**.
- **Why a separate `assistant-api`.** It is what the web app's generated TypeScript, the N1 worker,
  the launcher and the Python SDK share. Keeping it data-only means none of them compiles the
  engine, as `withnav-client-api` does for WithNav's clients.
- **Why the guard's decision is in core and its transaction in the engine.** The decision (which
  right, which floor rule) is a pure function tested exhaustively; the permit that proves it ran
  can only be built inside the engine's guard transaction. `Permit` has no public constructor, so an
  actuator without one does not compile (zoom 6, section 2), whatever crate implements the actuator.
- **Version.** The assistant crates keep their own version (`0.x`), not the workspace version that
  `nav` releases. The assistant is built and deployed separately.
- **Workspace dependencies.** A dependency only assistant crates use is declared in those crates,
  not in `[workspace.dependencies]`. Bumping a shared entry is a WithNav change and is reviewed as
  one **(default)**.
- **Linux-only code.** `assistant-launcher` and the engine's process-limit code compile on every
  target: off Linux the launcher binary only reports that it is unsupported, so the workspace's
  Windows CI (`cargo test --workspace` on `x86_64-pc-windows-msvc`) stays green **(default)**.

### 2.1 Modules of the host

| Module | Holds | Today's code it starts from |
| --- | --- | --- |
| `main.rs`, `cli/` | `serve`, offline `settings get` and `settings set` (zoom 10, 7.1), `health` | `main.rs` |
| `wiring.rs` | builds the engine, the persona services and the adapters; starts and stops them in order | `main.rs` |
| `personas/` | one harness `Service` per persona version, their compositions, the tool gate (section 5.2), the engine tools adapted to the harness `Tool` trait, owner messages, the mapping of harness permission requests to cards | `persona_host.rs`, `persona_mcp.rs`, `profile.rs`, `personas.rs`, `ask.rs` |
| `models.rs` | adapters of the `Models` port: Jev through `withnav-provider`'s `DecisionModel`, wrapped in the harness's `Recorded` like every Instinct caller; chat calls through `ModelClient` | `decision_flows.rs`, `host.rs` |
| `web/` | axum routes, the stream, owner and browser authentication, the embedded web app (`crates/assistant/web/dist`) | `api.rs`, `api/`, `auth.rs`, `pairing.rs`, `assets.rs`, `channels.rs` |
| `telegram/` | the poller and the Bot API client; the Telegram send actuator | `gateway/telegram.rs` |
| `mail/` | the Thunderbird connector: discovery, listing, local filtering and extraction, then one engine admission call per batch (zoom 7, section 5) | `mail/thunderbird.rs` |
| `dirs.rs` | the assistant's directories, kept apart from WithNav's | `dirs.rs` |

## 3. Processes

```mermaid
flowchart LR
    subgraph ENG["Engine process: assistant serve (user withnav-assistant)"]
        web["Web API + stream"]
        tg["Telegram gateway"]
        mail["Mail connector"]
        engine["Engine runtime<br/>writer thread, workers,<br/>dispatcher, scheduler, broker"]
        personas["Persona services<br/>(harness, one per persona version)"]
    end
    subgraph N1P["N1 worker pool"]
        w1["assistant-n1-worker"]
    end
    subgraph LCH["Launcher (user withnav-ext)"]
        launcher["assistant-launcher"]
    end
    subgraph SBX["Sandbox, one per invocation"]
        ext["N2 extension<br/>(CPython + SDK)"]
    end
    db[("engine.db,<br/>persona history stores")]
    tb["Thunderbird<br/>(loopback JSON-RPC)"]
    out(("Telegram, model<br/>providers, declared origins"))

    engine --- db
    personas --- db
    engine -- "frames on stdio" --> w1
    engine -- "Unix socket:<br/>bundle hash + profile" --> launcher --> ext
    ext <-- "stdio JSON-RPC" --> engine
    mail --> tb
    tg --> out
    engine -- "egress (broker)" --> out
    personas -- "model calls" --> out
```

- **One engine process** holds the database, the vault key, the web listener, the Telegram gateway,
  the mail connector and the persona services. Persona sessions run in it as harness services, as
  today **(default; pending decision 2)**.
- **N1 workers** are child processes in their own process group with an empty environment, memory
  and CPU limits (zoom 5, section 2). Once the launcher passes its probe on the host (zoom 8,
  section 6), the pool spawns them through the launcher with an `n1` profile (no network, no
  writable file system), so an interpreter escape lands as `withnav-ext`, not as the engine's user
  **(default; depends on zooms 5 and 8)**.
- **N2 extensions** never run in the engine process (product spec section 12, ADR 0017): one
  sandboxed process per invocation, started by the launcher (zoom 8, section 5).
- **The engine spawns its children with its own small supervision code** (cleared environment,
  process group, kill on drop, bounded line framing). The harness's MCP connection does the same
  inline in a private function; extracting it would touch WithNav's MCP start-up path for about 40
  lines of code, so the pattern is reused, not the function **(default)**.
- **Deployment** on the owner's host (NixOS): a NixOS module in `nix/`, exposed by the flake, with
  two system users, the engine and launcher services, the launcher's socket, the delegated cgroup
  subtree and the systemd encrypted credentials of zoom 6 (6.1); the packages pin CPython,
  bubblewrap and the N1 runtime **(default; depends on zoom 8)**.

## 4. Ports between the engine and the host

The engine declares what it needs from the outside as traits; the host implements them over the
harness and the network; engine tests implement them with fakes.

| Port | The engine asks | Host implementation | Engine test fake |
| --- | --- | --- | --- |
| `PersonaSessions` | start a task session keyed by (task, lock generation) with a briefing and an allowed tool set; deliver a next turn; stop; report usage per step | harness `Service` per persona version (section 5) | scripted session that calls engine tools in order |
| `StepSessions` | run an `llm` step with tools, or an `agent` step, bounded by turns and budget (zoom 3) | a harness session on the persona's service with the step's tool set | scripted session |
| `Models` | decide (bounded answer, `unsure`), tool-less LLM call with an output schema, with tokens for cost | `DecisionModel` (Jev) and `ModelClient` | fixed answers, call counter |
| `Actuator` | perform one effect, given a `Permit` | Telegram send, mail send (when the connector can), in the host | recording fake, failure and timeout modes |
| `ModelCatalog` | does this model exist, offer the needed API, have a price | the harness's assignment check (zoom 10, 7.3) | static table |
| `Clock` | now, sleep until | tokio | controlled clock |

- The launcher client and the N1 pool client stay inside the engine: they speak `assistant-api`
  frames over a socket or pipes and need nothing from the harness.
- **Cost is computed in the engine** from the tokens each port reports and the price table in
  settings (zoom 4, 5.1). The harness counts tokens, not cost; no harness change is needed.

## 5. Reusing the harness

### 5.1 What is reused, and how

| Harness part | Used for | Through |
| --- | --- | --- |
| Session service, agent loop, compaction, context budget | persona task sessions, owner conversations, `llm`/`agent` steps | `Service::with_composition_and_mcp`, one service per persona version |
| `HostComposition` | each persona's contract, roster, tool ceiling, no local instruction files, its flow profile, its summary prompt | the existing fields, as `profile.rs` does today |
| `SessionHooks::configure_session_actor` | registering the engine tools (finish, call workflow, kanban, key-value, memory, outputs) and setting the gate of 5.2 | existing hook, called on create and resume |
| Bus next-turn delivery | an owner message during a turn; a background result for a waiting session (zoom 10, section 2) | existing |
| Live events (`llm.delta`, usage) | ephemeral web stream deltas (zoom 10, 2); per-step usage for cost | the `Subscription` given to `SessionHooks::started` |
| Session store | persona conversation history, one store per persona, backed up with `engine.db` (zoom 2, 6) | `SessionConfig.history_db` |
| Permission decision, fixed floor, rules | first line on every harness tool call; a written deny stays final | existing, unchanged |
| MCP manager | non-secret persona MCP servers (e.g. Shopper's search) | `ToolScope`, as `persona_mcp.rs` does today |
| Provider layer, `DecisionModel`, `Recorded` | model calls, Jev, the injection filter | `withnav-provider` through the harness re-export |
| Skills | persona skills from the persona definition | existing discovery with the persona's roots |
| `test-support` | scripted model streams and test points in host tests | existing feature |

**Not reused:**

- **The harness secret store** (`secrets/`, a plain-text workspace file): engine personas never use
  it (zoom 2, section 8). **No vault value ever enters a harness component**: a call that needs a
  secret is an engine actuator or an engine-spawned process, adapted into the session as a tool,
  and its result is masked by core's masker before it crosses back into the harness. The harness's
  redaction therefore never needs vault values **(default)**.
- **The harness `bash` tool** is never in an assistant ceiling. If the owner grants personas a shell
  (zoom 6, pending decision 2), it is an engine tool that runs through the launcher, not the
  harness's unconfined `bash` **(pending; depends on zoom 6)**.
- **The harness permission question as a consent channel.** When the harness raises a permission
  question in a persona session (a credential path, an unresolved path), the host turns it into a
  card answered by the owner (zoom 6, section 4); the turn keeps its lock while it waits (zoom 4,
  section 4).

### 5.2 The one harness seam: a host tool gate

Zoom 6 (section 2) plugs the assistant's rights check into the harness's per-call authorization.
Reading `permission/decide.rs` on 2026-12-07 shows that this path does not reach every call: a read
inside the readable roots, a write in a temporary directory, bypass and an `allow` rule all run
without asking the permission flows (decision steps 6 to 8 of ADR 0015). A rights check placed
there would miss those calls, and revocation must be immediate (zoom 6, section 1).

The harness therefore gains one additive seam **(default)**:

- `HostComposition` gets an optional **tool gate**, `None` in `HostComposition::withnav()`.
- The agent loop asks it **once per call, after the permission decision allowed the call and
  before the tool runs**, for every tool kind: native, MCP, skill, subagent task. It answers
  `Run` or `Refuse(reason)`; a refusal becomes the call's tool error, never a permission question.
- It can only narrow: a call the permission decision refused never reaches it.
- The assistant's gate reads the session's allowed tool set and the persona's live rights from the
  engine, so a revocation applies to the next call of a running session, and an `agent` step's
  session holds only the step's tools.

```mermaid
sequenceDiagram
    participant M as Model
    participant L as Harness agent loop
    participant P as Harness permission decision
    participant G as Assistant tool gate (host)
    participant E as Engine
    participant T as Tool

    M->>L: tool call
    L->>P: decide (deny rules, floor, rules, flows)
    alt refused or asks
        P-->>L: deny / question (question becomes a card)
    else allowed
        P-->>L: run
        L->>G: gate(session, tool, arguments)
        G->>E: allowed tool set and live rights
        alt refused
            G-->>L: refuse(reason): tool error
        else engine tool with an effect
            G-->>L: run
            L->>T: call
            T->>E: guard transaction, commit 1, permit
            E-->>T: result, masked
        else harness tool
            G-->>L: run
            L->>T: call
        end
    end
```

Alternative considered: replace each harness tool in a persona's registry with a wrapper that asks
the engine. Rejected: an MCP tool-list refresh installs unwrapped tools again, and every new harness
tool would need a new wrapper.

### 5.3 Rules for any harness change made for the assistant

- **Additive and off for WithNav.** WithNav's composition keeps every current value; a new field
  defaults to WithNav's behaviour.
- **Two tests per seam**: one proving WithNav's path is unchanged (the existing suite, plus a test
  pinning `HostComposition::withnav()`), one exercising the seam.
- **Reviewed as a WithNav change**: its own pull request into `develop`, the full checklist of
  `AGENTS.md`, a `CHANGELOG.md` line only if WithNav's behaviour changes, which a seam must not do.
- **Never move a WithNav default for the assistant.** If the assistant needs different behaviour
  (stricter masking, a 12-character minimum for secrets), it implements it on its side of the
  boundary.

### 5.4 Points to verify in the harness

- **(assumption)** Native registry tools have no generic call deadline (MCP calls do:
  `call_timeout_ms`, 60 s by default). The synchronous `call workflow` tool is therefore a native
  engine tool, never an MCP tool (zoom 1, section 7). The root watchdog's stall timers must be
  checked against a three-minute synchronous call; if they would stop the session, the host's
  settings for that watchdog are used, not a new seam.
- **(assumption)** The harness fixed floor's "protected" paths derive from the `SessionConfig`
  directories, so persona writes to the assistant's own configuration and database ask; to confirm
  with a test, since the floor was written for WithNav's paths.
- **(assumption)** A child session of a persona inherits its service's composition, gate included
  (one composition per service, `persona_host.rs`).
- **(assumption)** `configure_session_actor` runs on resume as on create, so engine tools and the
  gate are installed again after a restart.

## 6. Personas over the harness

- **One service per persona version.** A service applies one composition to all its sessions, and
  a new persona version applies to new sessions only (zoom 3, section 4). On activation the host
  starts the new version's service; the old one takes no new session and stops when its last
  session ends **(default)**. Created personas get their service at run time (zoom 4, section 7).
- **Tool ceiling** = the tools of the persona definition; the gate narrows further per session and
  applies revocations at once.
- **Owner text** enters only as `OwnerText`, built after channel authentication, as today.
- **Sessions per task** are keyed by (task, lock generation); the host loop around the session
  renews the task lock and stops the session when the lock is lost (zoom 4, section 4).
- **Cost ceiling per task**: the host stops the session when the usage the engine computed passes
  it; one call may overshoot by its own cost **(default)**.

## 7. Where new code goes

- A wire body (web, input API, N1 frame, extension frame, launcher request): `assistant-api`.
- A rule that decides without I/O (validation, an expression, a transition, a guard rule, a time
  computation): `assistant-core`.
- Anything that reads or writes `engine.db`: `assistant-engine/src/store/`, called by the engine
  module that owns the behaviour.
- A new effect: an `Actuator` implementation; engine-internal effects in the engine, effects over a
  network client of the host in the host.
- A persona-facing tool: its operation and schema in the engine, its harness adapter in the host's
  `personas/`.
- A new surface route or Telegram behaviour: the host's `web/` or `telegram/`.
- Anything that executes generated code: never in the engine or host process.
- Test seams (crash points after each commit, clock control): an engine `test-support` feature,
  no-ops without it, following the harness's `session/test_points.rs` convention.

## 8. From today's crate to the engine

Today's `assistant` crate runs a fixed invoice workflow on `work.db`. Zoom 2 starts from a fresh
schema (the proof of concept never ran on real data), so nothing runs both ways at once.

| Today | Becomes |
| --- | --- |
| `workflow/` (invoice runtime, mandate, edit, bridge, extraction) | replaced by the engine; its owner-only grants, exact-version approval, edit replay sandbox and diagnostics are carried into core (validation) and the engine (simulation), then deleted |
| `store.rs`, `domain.rs` (`work.db`) | replaced by `engine.db`; the atomic mail cursor and the Telegram outbox states move into `store/` |
| `ask.rs` | the host's `personas/`, its durable queue in `engine.db` |
| `routine.rs`, `facts.rs`, `host.rs` (daily digest, observation analysis) | the digest becomes a scheduled coordinator workflow (product spec 10.1); the rest is deleted |
| `settings.rs` (`assistant.json`) | read once to seed the `setting` table (zoom 10, 7.1) |
| `mailbox.rs`, `seed.rs` | test fakes and fixtures only |
| `persona_host.rs`, `persona_mcp.rs`, `gateway/`, `mail/`, `api.rs`, `pairing.rs`, `auth.rs`, `dirs.rs` | stay in the host, adapted to the engine |

Order **(default)**: the new library crates first, with no change to the running binary; the
harness gate as its own pull request; then the host switches to the engine and the invoice runtime
is deleted in the same series; the N1 worker after the zoom 5 trial; the launcher and the broker
after zoom 8 is reviewed.

## 9. Cross-chapter dependencies

| Chapter | What this chapter needs or changes |
| --- | --- |
| [Zoom 1](01-execution-core.md) | `call workflow` is a native engine tool, not MCP, so no harness deadline applies (5.4) |
| [Zoom 2](02-data-and-storage.md) | the store is an engine module; persona history stores are one per persona and are backed up with `engine.db` |
| [Zoom 3](03-definitions.md) | definition validation lives in core; simulation in the engine; a persona version maps to one harness service |
| [Zoom 4](04-kanban-and-dispatcher.md) | the dispatcher starts sessions through `PersonaSessions`; cost is computed in the engine |
| [Zoom 5](05-code-n0-n1.md) | N0 in core; the worker binary and its spawn through the launcher; **the runtime choice waits for the trial** |
| [Zoom 6](06-rights-guard-secrets.md) | **section 2 should name the tool gate of 5.2**, since the permission path skips allowed and free calls; masking lives in core; **its three pending decisions**: the revoke gesture and paired secret entry change only host routes, the shell decision decides whether an engine shell tool exists (5.1) |
| [Zoom 7](07-inputs-and-apis.md) | its DTOs live in `assistant-api`; TypeScript and the OpenAPI document are generated from them and checked in CI; **its shapes follow its review, still pending** |
| [Zoom 8](08-n2-extensions.md) | broker and egress in the engine, launcher crate, SDK in `assistant-api`, NixOS module (section 3); **drafted in parallel, not reviewed** |
| [Zoom 10](10-surfaces.md) | gateway, web API and settings code live in the host (2.1); `conversation.delta` comes from the harness's `llm.delta` events |
| [ARCHITECTURE.md](../../../ARCHITECTURE.md) | its "Workspace crates" table and "Where new code goes" list gain the new crates when their code lands |

## 10. Owner decisions

1. **Release packaging (decided):** the assistant stays out of WithNav's public releases. It is
   built from the repository's Nix flake for its own deployment and retains separate versioning.
   Pull requests still build and test the assistant in CI.
2. **Persona isolation (decided):** in the first version, persona sessions run in the engine
   process, with **no shell**. Their file tools are confined to the persona folder on the resolved
   target, unconditionally. Local programs started for personas (stdio MCP servers) stay disabled
   until their isolation is verified on the host; persona MCP is HTTP only. A separate
   persona-host process under its own system user remains possible later through the
   `PersonaSessions` port, without touching the engine.

## 11. Checks

| Contract | Proof |
| --- | --- |
| No WithNav crate depends on an assistant crate | `cargo tree -e normal` of `withnav`, `withnav-harness`, `withnav-provider`, `withnav-tui` lists no `assistant`; a CI script fails otherwise |
| No assistant crate depends on the `withnav` root | `cargo tree -e normal -p <each assistant crate>` lists no `withnav v` |
| `assistant-api` is data only; `assistant-core` does no I/O | their `cargo tree` lists no `tokio`, `reqwest`, `rusqlite`, `axum` |
| The engine never compiles the harness | `cargo tree -p assistant-engine -e normal` lists no `withnav-harness`, no `axum` |
| The worker and the launcher carry the smallest dependency set | their `cargo tree` lists no `rusqlite`, `reqwest`, engine or harness |
| SQL exists only in the store module | engine `clippy.toml` disallows `rusqlite` types; a query outside `store/` fails `clippy -D warnings` |
| An actuator cannot run without a permit | `compile_fail` doctest building a `Permit` outside the guard |
| WithNav's composition is unchanged | harness test pinning every field of `HostComposition::withnav()`, gate `None`; WithNav's full suite unchanged |
| The gate is asked once per allowed call, for every tool kind | harness test with a counting gate: free read, temporary write, allow rule, bypass, MCP, skill, subagent task |
| The gate only narrows | a deny rule and a floor question never reach the gate; a refusal yields a tool error and no permission question |
| A revocation reaches a running session's next call | revoke between two calls of one turn |
| An `agent` step's session holds only its declared tools | step declaring one tool calls another: refused by the gate |
| Engine tools and the gate survive a restart and reach child sessions | resume a persona session; spawn a subagent; call a gated tool |
| No vault value reaches a harness component | secret-bearing fake API echoing the token: scan persona history store, harness logs, `instinct-calls.jsonl`, events |
| The harness `bash` tool is never in an assistant ceiling | test over every persona composition the host builds |
| Persona file tools cannot reach outside the persona folder | `read`, `write`, `grep`, `glob` on `engine.db`, the configuration and credentials directories, a symlink into them |
| A persona version change starts new sessions on the new service and lets old ones finish | activate v2 during a v1 task session |
| A three-minute synchronous workflow call is not cut by the harness | fake slow workflow under the root watchdog |
| The workspace still builds and tests on Windows | existing Windows CI job, with the Linux-only crates stubbed |
| Release builds carry no test seam | existing `cargo check --workspace --release` |
| A killed N1 worker or an unavailable launcher does not stop the engine | kill a worker mid-run; stop the launcher during an N2 call |
| Generated TypeScript and OpenAPI match `assistant-api` | regenerate in CI, fail on diff (with zoom 7) |
| Today's assistant directories rule still holds | existing `dirs.rs` tests: no overlap with WithNav's directories |
