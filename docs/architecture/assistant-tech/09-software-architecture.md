# Technical specification 9: software architecture

Status: **in service in part**. Written 2026-12-08 as a design; checked against the code of release
0.11.0 on 2026-12-22. The map of the code as it is: [ARCHITECTURE.md](../../../ARCHITECTURE.md).
An « As built » paragraph wins over the design text around it. Product specification:
[assistant-engine.md](../assistant-engine.md) (section 12, row "Software architecture": WithNav
behaviour unchanged, N2 outside the engine process; Annex A). Codebase map:
[ARCHITECTURE.md](../../../ARCHITECTURE.md). Decision records:
[ADR 0017](../../adr/0017-assistant-generic-engine.md),
[ADR 0018](../../adr/0018-assistant-sqlite-storage.md).

**Where this chapter stands**

- **In service:** the six crates and their dependency direction (section 2), one engine process with
  N1 workers beside it (section 3), the tool gate (section 5.2), the confinement of file tools
  (section 5.3).
- **Different from the design:** a persona may be granted a shell, direct network access and local MCP
  programs (sections 5.4 and 10); the assistant ships in WithNav's releases (section 10); provider
  keys stay in `config/auth.json` (section 10).
- **Not built:** the launcher and N2, postponed by the owner on 2026-12-21; the host-supplied provider
  credential source; per-persona cost; the NixOS module.

Scope: which crates and processes the engine is made of, what each may depend on, how the
assistant reuses the shared WithNav harness (`crates/withnav-harness`, the session library that
both `nav` and the assistant run on: agent loop, tools, session service, permissions, MCP), and
which checks prove that none of it changes WithNav. What each component does is specified in
zooms 1 to 8 and 10; this chapter says where it lives, what it may touch, and who stops it when it
tries to touch something else.

Labels used below: **(default)** is a routine technical choice made here, revisable without the
owner; **(assumption)** is something read in the code or another chapter that must be confirmed at
implementation; **(depends on zoom N)** names a choice another chapter owns; **(pending)** waits for
an owner decision (section 10).

## 1. Boundaries at a glance

**As built.** Rows A to E, G and I are in service. F is in service through the tool gate. H is in
service for named secrets, not for provider keys. J is in service for N1; N2 does not exist. In K,
costs do not exist and a task's lock is never renewed
([ADR 0029](../../adr/0029-automatic-tasks.md)). The « Status » column is the one of 2026-12-08.

Each row is a line that code must not cross, the mechanism that stops it, what happens when
something tries, how a test proves it, and whether it is settled. The checks of section 11 are
grouped by the same boundaries.

| Boundary | Enforcer | On a crossing attempt | Proof (section 11) | Status |
| --- | --- | --- | --- | --- |
| A. WithNav never depends on the assistant | build graph, checked by a CI script over `cargo tree` | CI fails | A1–A4 | decided |
| B. WithNav builds with the same dependency features alone and in the workspace | CI diff of resolved features | CI fails | B1 | decided |
| C. The engine never compiles the harness; pure crates do no I/O | build graph | CI fails | C1–C3 | decided |
| D. SQL only in the engine's store module | clippy `disallowed_types` | `clippy -D warnings` fails | D1 | decided |
| E. No effect without the guard | the `Permit` type | does not compile | E1–E2 | decided |
| F. A persona tool call never exceeds the persona's live rights | the tool gate policy (harness seam, host implementation) | the call is refused as a tool error; the gate failing also refuses | F1–F9 | proposed gate seam |
| G. Persona file tools stay in the persona folder | the gate on the harness's resolved target | tool error | G1–G3 | decided by the owner |
| H. Secrets stay out of sessions | vault in the engine, masking, no harness secret tool | value replaced by its name; the call is refused | H1–H3 | decided; transport seam unverified |
| I. Only the owner's authenticated action speaks as the owner | `OwnerText` built by the host's owner routes only | `403 owner_only` before anything is queued | I1 | decided |
| J. Generated code never runs in the engine process | N1 worker processes; launcher and sandbox for N2 | the child is killed; the step fails | J1–J4 | blocked on zooms 5 and 8 |
| K. Persona sessions behave under engine limits | ports and engine-owned tasks | the run continues, the result is attached to the task | K1–K4 | contract decided; watchdog spike open |

**Build-enforced edges and reviewed rules are different things.** Rows A to E fail the build
without anyone reading the code. Rows F to K are design rules: each has tests, but a new code path
that forgets them is caught by review and by those tests, not by the compiler. Section 11 marks
each check with its kind.

## 2. Crates

**As built.** The six crates exist with these edges, checked by
`scripts/ci/check_assistant_boundaries.py`. `assistant-launcher` only prints that it is not
implemented. Later additions: `withnav-session-http`, shared by `nav` and the assistant, and
`assistant-n1-worker`'s supervisor, used by the host. `assistant-core` does without `similar` and a
JSON Schema crate; `assistant-engine` has no `reqwest`, since the host makes every request. The crates
named `assistant-poc*` are the prototype: only its web page is still used, built into the binary.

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

| Crate | Role in one line | May depend on | Never depends on |
| --- | --- | --- | --- |
| `assistant-api` (new) | wire contracts, data only | `serde`, `serde_json`, `time`, `ulid`, `thiserror` | `tokio`, `reqwest`, `rusqlite`, `axum`, any other workspace crate |
| `assistant-core` (new) | rules that decide without I/O | `assistant-api`, `serde_json`, `jiff`, `sha2`, a JSON Schema validator, `similar` | `tokio`, `rusqlite`, `reqwest`, `axum`, `withnav-harness`, `withnav` |
| `assistant-engine` (new) | the runtime and the only owner of `engine.db` | `assistant-core`, `assistant-api`, `rusqlite`, `tokio`, `reqwest` (egress), an authenticated-encryption crate | `withnav-harness`, `withnav`, `axum` |
| `assistant` (existing, becomes the host) | the binary that wires the engine to the harness, the network and the owner | the three crates above, `withnav-harness`, `instinct-flow`, `axum`, `reqwest` | `withnav` |
| `assistant-n1-worker` (new) | runs one N1 transform per frame | `assistant-api`, the pinned N1 runtime | everything else |
| `assistant-launcher` (new) | builds sandboxes for N2 (and N1, section 3) | `assistant-api`, `nix` and the Linux isolation crates it needs | `rusqlite`, `reqwest`, engine, harness |

What each crate owns:

- **`assistant-api`**
  - the input envelope and acknowledgement bodies (zoom 7);
  - web API request, response and stream bodies (zoom 10);
  - N1 worker frames (zoom 5);
  - extension protocol frames and manifest types (zoom 8);
  - the launcher's spawn, kill and lease messages (section 3);
  - the Python SDK of N2 extensions, and golden frames shared by its tests and the Rust side.
- **`assistant-core`**
  - definitions: documents, canonical JSON and hash, JSON Schema validation, lexical scope, the
    other validation rules, diff by step id and rights delta (zoom 3);
  - N0: parser, checker, evaluator and the `dates` module (zoom 5);
  - transition functions of runs, tasks, cards and effects (zooms 1, 4), and effect classes;
  - the guard's decision over a snapshot of rights, and the fixed floor (zoom 6);
  - schedule arithmetic: catch-up and daylight-saving rules;
  - secret masking over a set of values (zoom 6, 6.3);
  - the tool gate's decision over a session's allowed set and a resolved target (section 5.2).
- **`assistant-engine`**
  - `store/`: schema, migrations, the writer thread, read connections, backups (zoom 2);
  - admission (zoom 7); workers, checkpoints and effect records (zoom 1);
  - the guard transaction and permits (zoom 6);
  - the kanban, the dispatcher, the scheduler (zoom 4); simulation (zoom 3);
  - the vault; the N1 pool client (zoom 5); the extension broker and egress client (zoom 8);
  - the change log behind the web stream;
  - the operations and schemas of persona-facing tools, including `web_fetch` (section 5.4);
  - the ports of section 4.
- **`assistant`** (host): see section 2.1.
- **`assistant-n1-worker`**: reads one frame, runs `transform(input, now)` under the runtime's
  limits, writes one frame (zoom 5). No `tokio`, `rusqlite`, `reqwest`, engine or harness.
- **`assistant-launcher`**: accepts a bundle hash, sealed bundle descriptor and profile from the engine's user only, builds
  the sandbox using pipes created and passed by the engine, and kills it when its lease ends (section 3). It
  never runs a command line it receives.

Why it is cut this way:

- **The engine is one crate, with the store as a module.** Admission, checkpoints, the guard and
  commit 1 are single transactions (zooms 1, 2, 6); a separate store crate would need an interface
  as wide as the engine. Instead `rusqlite` types are private to `store/`: the engine's
  `clippy.toml` lists them under `disallowed_types`, the `store` module alone allows them, and
  nothing `store/` exports is or contains a `rusqlite` type **(default)**. Example: a dispatcher
  function that takes a `rusqlite::Transaction` fails `clippy -D warnings`; it calls a `store`
  function that takes plain values instead.
- **`assistant-api` is separate.** The web app's generated TypeScript, the N1 worker, the launcher
  and the Python SDK share it without compiling the engine, as `withnav-client-api` does for
  WithNav's clients.
- **The guard's decision is in core, its transaction in the engine.** The decision is a pure
  function tested exhaustively; only the guard transaction can produce the proof that it ran, a
  `Permit` (section 2.2).
- **Version.** The assistant crates keep their own version (`0.x`), not the workspace version that
  `nav` releases. The assistant is built and deployed separately.
- **Workspace dependencies.** A dependency only assistant crates use is declared in those crates,
  not in `[workspace.dependencies]`. Bumping a shared entry is a WithNav change and is reviewed as
  one **(default)**.
- **Linux-only code.** `assistant-launcher` and the engine's process-limit code compile on every
  target: off Linux the launcher binary only reports that it is unsupported, so the workspace's
  Windows CI (`cargo test --workspace` on `x86_64-pc-windows-msvc`) stays green **(default)**.

### 2.1 Modules of the host

**As built.** The table is the plan of 2026-12-08. The host's modules today are listed under « Where
new code goes » in [ARCHITECTURE.md](../../../ARCHITECTURE.md). There is no `mail/` module: the mail
reader was removed on 2026-12-22. There is no `settings` command either.

| Module | Holds | Today's code it starts from |
| --- | --- | --- |
| `main.rs`, `cli/` | `serve`, offline `settings get` and `settings set` (zoom 10, 7.1), `health` | `main.rs` |
| `wiring.rs` | builds the engine, the persona services and the adapters; starts and stops them in order | `main.rs` |
| `personas/` | persona compositions (built only with a gate, section 5.2), one harness session service per persona version, the gate implementation, engine tools adapted to the harness tool trait, owner messages | `persona_host.rs`, `persona_mcp.rs`, `profile.rs`, `personas.rs`, `ask.rs` |
| `models.rs` | adapters of the `Models` port: Jev and chat models (section 4.2) | `decision_flows.rs`, `host.rs` |
| `web/` | axum routes, the stream, owner and browser authentication, the embedded web app (`crates/assistant/web/dist`) | `api.rs`, `api/`, `auth.rs`, `pairing.rs`, `assets.rs`, `channels.rs` |
| `telegram/` | the poller and the Bot API client; the Telegram send actuator | `gateway/telegram.rs` |
| `mail/` | the Thunderbird connector: discovery, listing, local filtering and extraction, then one engine admission call per batch (zoom 7, section 5) | `mail/thunderbird.rs` |
| `dirs.rs` | the assistant's directories, kept apart from WithNav's | `dirs.rs` |

### 2.2 The permit

**As built.** In service for the `tool` steps of workflows. Telegram messages of the assistant itself
(answers, notices, questions) are sent by the channel without a permit.

A **permit** is the value the guard transaction returns when it allowed an effect and wrote its
`dispatching` record (zoom 1, commit 1; zoom 6, section 2). Rules on the type **(default)**:

- it has no public constructor, and is neither `Clone` nor `Copy`;
- an actuator's `perform` takes it **by value**, so one permit is spent on one call;
- the network clients that produce effects (Telegram send, mail send, egress) keep their effectful
  methods private to the actuator module, or take `&Permit`; a read-only method needs none.

Example: the Telegram client's `send_message` is private to `telegram/actuator.rs`; the gateway's
poller can call `get_updates` but has no way to send without going through the actuator, which
needs a permit.

## 3. Processes

**As built.** One process, `assistant serve`, under the owner's account, and one short-lived
`assistant-n1-worker` per N1 program, started by the host
([ADR 0021](../../adr/0021-n1-worker-monty-supervised-process.md)). There is no worker pool, launcher,
sandbox, mail connector, separate system user or NixOS module. The service is a systemd *user* unit
written by `assistant install-service`. A granted MCP program or a `bash` command is a child process
of the host. The rest of this section is the design of 2026-12-08.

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
    db[("engine.db,<br/>history stores")]
    tb["Thunderbird<br/>(loopback JSON-RPC)"]
    out(("Telegram, model<br/>providers, declared origins"))

    engine --- db
    personas --- db
    engine -- "frames on stdio" --> w1
    engine -- "Unix socket: spawn,<br/>kill, lease" --> launcher --> ext
    ext <-- "stdio JSON-RPC" --> engine
    mail --> tb
    tg --> out
    engine -- "egress (broker,<br/>web_fetch)" --> out
    personas -- "model calls" --> out
```

- **One engine process** holds the database, the vault key, the web listener, the Telegram gateway,
  the mail connector and the persona services (owner decision 2).
- **N2 extensions** never run in the engine process (product spec section 12, ADR 0017): one
  sandboxed process per invocation, started by the launcher (zoom 8, section 5).
- **The launcher owns teardown** (zoom 8, section 5.2). The engine holds one connection and
  renews its lease every 5 s; expiry at 15 s or a closed connection kills all invocations on it.
  The launcher also owns per-invocation kills and deadline enforcement; on broker request it
  freezes and thaws the sandbox around a workflow card wait.
- **N1 workers** are child processes in their own process group with an empty environment and
  memory and CPU limits (zoom 5, section 2).
  - Before the launcher passes its isolation probe on the host (zoom 8, section 6), the engine
    spawns workers itself, **and only with Monty**: Monty grants no file, network or environment
    access unless the host provides it, so a plain child process is acceptable.
  - The **CPython fallback** of zoom 5 needs the launcher: CPython has full host access unless the
    operating system removes it, so it runs only under the launcher's `n1` profile (no network, no
    writable file system; payload under a subordinate UID, not the launcher user).
  - Once the probe passes, Monty workers also move under the launcher **(default)**, so an
    worker runs under a subordinate UID, not as the engine's user.
- **The engine spawns its own children with its own small supervision code** (cleared environment,
  process group, kill on drop, bounded line framing). The harness's MCP connection does the same in
  a private function; extracting it would touch WithNav's MCP start-up path for about 40 lines, so
  the pattern is reused, not the function **(default)**.
- **Deployment** on the owner's host (NixOS): a NixOS module in `nix/`, exposed by the flake, with
  two system users, the engine and launcher services, the launcher's socket, the delegated cgroup
  subtree and the systemd encrypted credentials of zoom 6 (6.1); the packages pin CPython,
  bubblewrap and the N1 runtime **(default; depends on zoom 8)**.
- **Bundles** (zoom 8, section 5.2): the engine owns the content-addressed store, verifies the
  bundle against the pinned definition and passes its hash and sealed memfd with the child pipe
  ends. The launcher checks the format and materializes it read-only; it does not open the store.
  Coordinated bundle backup and restore remain pending, as does the N1 closure identity.

## 4. Ports between the engine and the host

**As built.** The ports are in `crates/assistant-engine/src/ports/`. The host implements `tools`,
`agents`, `models`, `transform` and `admin`. There is no `PersonaSessions` or `ModelCatalog` port: the
host runs persona turns itself and asks the engine to claim and close the tasks. The rest of this
section is the design of 2026-12-08.

A **port** is a trait the engine declares for something it needs from outside; the host
implements it over the harness and the network, and engine tests implement it with fakes.

| Port | The engine asks | Host implementation | Engine test fake |
| --- | --- | --- | --- |
| `PersonaSessions` | start a task session keyed by (task, lock generation) with a briefing and an allowed tool set; start or reach the owner-conversation session of a persona; deliver a next turn; stop; report usage per step | harness session service per persona version (section 6) | scripted session that calls engine tools in order |
| `StepSessions` | run an `llm` step with tools, or an `agent` step, bounded by turns and budget (zoom 3) | step services (section 4.1) | scripted session |
| `Models` | decide (bounded answer, `unsure`); tool-less LLM call with an output schema; both report tokens | section 4.2 | fixed answers, call counter |
| `Actuator` | perform one effect, given a permit | Telegram send, mail send (when the connector can) | recording fake with failure and timeout modes |
| `ModelCatalog` | does this model exist, offer the needed API, have a price | the harness's assignment check (zoom 10, 7.3) | static table |
| `Clock` | now; sleep until | tokio | controlled clock |

The launcher client and the N1 pool client stay inside the engine: they speak `assistant-api`
frames and need nothing from the harness.

### 4.1 Contracts every port honours

- **Effects run on engine-owned tasks.** An engine tool called from a harness session hands the
  work to a task the engine spawned and only awaits its handle. When the harness cancels the tool
  call (the owner stops the turn, the session's lock is lost), the await is dropped but the engine
  task finishes commit 2 (zoom 1, 6.1). Example: the owner stops a persona while its `send` tool
  waits for Telegram; Telegram answers, and the effect is still recorded as `sent`, not left
  `dispatching`.
- **Sessions carry their identity into the gate.** Every session the host starts is registered in
  the engine with its kind, its root session id (the top-level session of a subagent tree) and the
  generation of the lock or claim it works under. The gate receives these on every call
  (section 5.2).
- **Each session kind has its own allowed tool set:**

  | Session kind | Allowed tools | Rights it acts with | History kept |
  | --- | --- | --- | --- |
  | task session | the persona definition's tools, narrowed by the task | the persona's live rights | the persona's history store |
  | owner conversation | the persona definition's tools; for the coordinator, also its structural-change tools that produce cards | the persona's live rights | the persona's history store |
  | `llm` step | only the tools the step declares; no persona contract, memory or skills (product spec 2.1) | the workflow's rights, from the run's pinned version | the step history store |
  | `agent` step | only the tools the node declares, with the persona's contract and skills | the workflow's rights, from the run's pinned version | the step history store |

- **Step sessions run on step services.** An `llm` step runs on a service whose composition is the
  step's fixed prompt with no persona; an `agent` step runs on a second service of the persona
  version whose history store is the **step history store**. Their transcripts are run history:
  purged with run contents after 30 days, or sooner for a sensitive workflow (zoom 2, section 5)
  **(default)**. Example: an `llm` step that extracted fields from a private mail has its
  transcript deleted with the run's node results, not kept for the life of a persona.

### 4.2 Model cost, Jev included

**As built.** Token counts of `decide` steps are kept in the run when the provider reports them. No
cost is computed: postponed by the owner on 2026-12-21, the model gateway handles budgets.

- **Cost is computed in the engine** from the tokens each port reports and the price table in
  settings (zoom 4, 5.1). The harness counts tokens, not cost; no harness change is needed for chat
  models.
- **Jev calls made by the engine** (decide nodes, the injection filter, N2 command review): the
  `Models` adapter calls the decision client (`SystemOneClient::decide`, which returns the answers
  and, when the server sends them, input and output tokens) directly, not through the harness's
  decision-model trait, which returns answers only. The adapter writes the call, its latency and
  its tokens into the run history, and the engine charges it at Jev's price-table entry. Jev runs
  locally, so its entry may be zero, but it must exist (zoom 4, 5.1: an unpriced model is refused).
- **Jev calls made inside the harness** for a persona session (permission flows, the session
  watchdogs, compaction pruning) never return tokens to the host. They are **counted, not
  charged** **(default)**: the host reads the harness's flow run records and its
  `instinct-calls.jsonl` log (one line per call, keyed by session id), adds the number of calls to
  the persona's daily usage, and shows it; the tasks-per-hour limit bounds them. Example: a task
  session whose 40 tool calls each asked the permission flow shows "40 decision calls" in the
  persona's usage and adds nothing to its cost.

## 5. Reusing the harness

### 5.1 What is reused, and how

| Harness part | Used for | Through |
| --- | --- | --- |
| Session service, agent loop, compaction, context budget | persona and step sessions | `Service::with_composition_and_mcp`, one service per persona version and per step kind |
| `HostComposition` (what a host gives each session: contract, agent roster, tool ceiling, flow profile, summary prompt) | each persona's composition; no local instruction files | the existing fields, plus the gate of 5.2 |
| `SessionHooks::configure_session_actor` (host callback when a session is built or resumed) | registering engine tools (finish, call workflow, kanban, key-value, memory, outputs, `web_fetch`) | existing hook |
| Bus next-turn delivery | an owner message during a turn; a background result for a waiting session (zoom 10, section 2) | existing |
| Live events (`llm.delta`, usage) | ephemeral web stream deltas (zoom 10, 2); per-step usage for cost | the subscription given to `SessionHooks::started` |
| Session store | persona conversation history, one store per persona; step history store | `SessionConfig.history_db` |
| Permission decision, fixed floor, rules | first line on every harness tool call; a written deny stays final | existing, unchanged |
| MCP manager | persona MCP servers, over HTTP or as local programs (section 5.4) | `ToolScope`, as `persona_mcp.rs` does today |
| Provider layer | chat model calls | `withnav-provider` through the harness |
| Skills | persona skills, stored under the persona folder | existing discovery with the persona's roots |
| `test-support` | scripted model streams and test points in host tests | existing feature |

Not reused, by rule:

- the harness secret store and its `request_secret` tool (section 5.4, boundary H);
- the harness editor and memory-register controls (section 5.4);
- yolo and bypass, the harness's two "skip the permission decision" modes (section 5.2).

### 5.2 The harness seam: the tool gate policy

**As built.** In service. One difference from the diagram below: in the owner's own conversation a
permission question is not refused by the gate, it becomes the owner's card.

**Why a seam is needed.** Zoom 6 (section 2) plugs the assistant's rights check into the
harness's per-call permission decision. Reading `permission/decide.rs` and `agent/loop.rs` on
2026-12-07 shows that this decision does not see every action:

- a read inside the readable roots, a write in a temporary directory, bypass and an `allow` rule
  all run without asking the permission flows (decision steps 6 to 8 of ADR 0015);
- yolo skips the decision entirely;
- the conversation controls (`task`, which starts a subagent; `steer_subagent` and
  `decide_subagent`, which drive one; `intent` and `reveal`, which act on the editor) and the
  memory-scope controls run without any decision;
- `skill` appends a skill's text to the conversation after its own validation;
- `ask` and `request_secret` end the turn to wait for a human, and a resumed session can run a call
  approved before the restart.

A rights check hooked into the decision would miss all of these, and revocation must reach the
next action (zoom 6, section 1).

**The seam.** `HostComposition` has an optional **tool gate**: a trait the harness
consults as a policy, immediately before every action an outside observer could notice, whatever
decided the call and whatever `ApprovedBy` value (the harness's record of what allowed it: yolo,
rule, bypass, flow or validation) it carries. The gate is consulted at these points:

| Point | Where in the harness | What a refusal prevents |
| --- | --- | --- |
| dispatch | before the registry dispatches a tool in `execute_call`, on every path into it (the decided path, the yolo path, the conversation and memory controls) | the tool running: no file touched, no child session, no effect |
| skill load | in `run_skill`, before the skill's content is appended | the skill text entering the transcript |
| yield | before the turn yields for `ask`, `request_secret` or a permission question | the pending question being created |
| resume | before a call approved before a restart runs, on the resume path of `resolve_permission` | the stale approval being used |

Rules of the seam:

- **It answers `Run` or `Refuse(reason)`.** A refusal becomes the call's tool error: the model
  reads the reason, no question is yielded, no content appended, no child created, no effect
  recorded. Example: a persona whose right on workflow Invoices was revoked one minute ago calls
  `call_workflow` again; the gate refuses, the model reads "the right to run Invoices was revoked",
  and no run is created.
- **It only narrows.** A call the permission decision denied never reaches the dispatch point.
- **It fails closed.** A gate that returns an error, a session the engine does not know, or an
  engine that does not answer, all refuse.
- **WithNav passes `None`.** With no gate the harness does exactly what it does today: same
  outcomes, same events in the same order (check F9).
- **No persona composition exists without a gate.** The host builds every persona and step
  composition through one constructor that takes the gate as a required argument; the harness
  field stays optional only for WithNav **(default)**.
- **Persona sessions never enter yolo or bypass.** The host exposes no route or command that sets
  them. In the harness, a composition with a gate makes the service's bypass setter refuse to turn
  bypass on, and the start or resume of a root session refuse yolo, both with
  `PermissionSkipRefused` (`409 permission_skip_refused`) before anything of the session is built
  or recorded. No separate check reads a resumed session's stored bypass: every resume already
  records bypass off before its runtime starts, and the setter answers a stopped session with
  `ResumeRequired` (as built 2026-12-11). The gate is consulted under yolo anyway, so even a
  mistake there cannot skip it.

**What the gate receives**: the session kind, session id, root session id and lock or claim
generation (section 4.1); the point; the tool name; the arguments; and for file tools the
**bound target**, the absolute path the harness computed exactly as the tool will use it
(symbolic links and `..` resolved). The harness binds it once, before the decision, when a gate is
present: the same target is given to the gate at admission, at a saved rule and at dispatch; the
rules are looked up, the permission flows asked, the question's scope set and the "Always" rules
proposed for it (only the fixed floor and the arguments the card shows keep the call's own
spelling); the approved run uses it. A call whose path resolves to another file by the time its
card would be published, its rule saved or its run started is refused, with no card and no rule, and a path with no single identity (unresolvable, through a dangling link)
binds no target (as built 2026-12-11). WithNav, with no gate, keeps resolving its target after the
decision as before. Concurrent hostile changes between that last check and the write stay out of
scope, as in ADR 0015. The decision itself is a pure function in `assistant-core`;
the host implementation reads the session's allowed set and live rights from the engine.

```mermaid
sequenceDiagram
    participant M as Model
    participant L as Harness agent loop
    participant P as Harness permission decision
    participant G as Tool gate (host)
    participant E as Engine
    participant T as Tool

    M->>L: tool call
    opt decided path (not yolo, not a control)
        L->>P: deny rules, floor, rules, flows
        P-->>L: run, deny, or question
    end
    alt denied
        L-->>M: tool error
    else question would be asked
        L->>G: gate(yield)
        G-->>L: refuse: harness questions are not used in persona sessions
        L-->>M: tool error
    else run
        L->>G: gate(dispatch, session, generation, tool, resolved target)
        G->>E: allowed set, live rights, lock generation
        alt refused, unknown session or gate error
            G-->>L: refuse(reason)
            L-->>M: tool error
        else allowed
            G-->>L: run
            L->>T: call
            opt engine tool with an effect
                T->>E: guard transaction, commit 1, permit
                E-->>T: masked result
            end
            T-->>L: result
        end
    end
```

Alternative considered: wrap each harness tool in a persona's registry with a checking wrapper.
Rejected: an MCP tool-list refresh installs unwrapped tools again, skill loads and yields are not
tool dispatches, and every new harness tool would need a new wrapper.

### 5.3 The fixed floor of persona files

Owner decision 2 confines file tools to the persona's root; the owner's decision of 2026-12-10
lets the **owner's own conversation** reach further with his card ("the coordinator may ask to
access other paths, the floor is always refused"). The harness's own floor and roots were written
for a developer's workspace and allow more: a write into a temporary or scratch directory runs
without a rule, and credentials raise a question. The gate therefore applies its own rule on the
bound target (`Confinement` in `grants.rs`, pure parts in `assistant-core::confinement`; as built
2026-12-11):

- **The floor, refused at admission with no card, no pending decision and nothing created:** a
  credential (the harness's own classifier: `SENSITIVE_NAMES` and the server owner record), the
  assistant's configuration directory, its persona definitions directory (skills load through the
  `skill` tool only), its data directory (`engine.db`, `withnav.db`, persona databases) and
  workspace, WithNav's configuration and data directories, and the per-user directories of the
  assistant's earlier names (`withnav-assistant`, `withnav-assistant-poc`). Each directory is
  protected whole, as written and resolved, and the check covers the requested spelling (`~`
  expanded, `..` applied) and the resolved target. A `grep` or `glob` whose search root contains
  or lies in a protected directory is refused, so is a `glob` pattern that is absolute or holds
  `..`, a write (`write`, `edit`) into a skill or agent folder (`.agents`, `.claude`, `.opencode`,
  `.skills`), and a path a link leads elsewhere or nowhere.
- **Inside the persona's root:** the call goes on to the harness's decision (rules, permission
  flow, the owner's card when the flow asks).
- **Outside the root, not the floor:** in an owner conversation the call goes on to the harness's
  usual decision, which may raise the owner's card; such a card allows a write once only, never as
  a rule: the gate refuses to save a write's rule outside the root, so the harness offers no
  Always on that card, and the persona route refuses Always with `409 permission_once_only`. A
  write inside the root may be allowed Always: its card offers it (the harness asks the gate
  whether it would save the rules), and the rule saved is the exact tool and file, for that
  persona in that root only (an agent scope holding both), never its folder: a root later given
  to another persona, or the persona moved elsewhere, asks again. A target whose path is not
  valid UTF-8 is never bound, so it is refused. A read may be allowed Always. In a session
  with no owner (a task, a scheduled run) the call is refused. Owner or no owner is bound when the
  host composes the persona's service (`Presence`), inherited by its children, never read from a
  session or the model.
- **No silent write location:** the persona service's session hook gives every session, fresh,
  resumed or child, its root as only writable root, and removes the harness's scratch and system
  temporary roots, so a write anywhere else passes the full decision.
- Consequence for zoom 4 (section 4): in an owner conversation a turn may pause on the owner's
  card. A session with no owner is refused everything outside its root, but its calls inside the
  root still go through the permission flow, which may ask; how an unattended session answers
  such a question is left to the task sessions' design (section 9).
- **Owner or not is fixed at the host's start.** Every persona host start names its presence;
  the web host serving the owner's conversations passes owner. An unattended Coordinator gets
  no engine write either (`task_create`, `workflow_propose`).
- **The paths compared are the harness's.** The gate checks the requested spelling (`~`
  expanded, `..` applied), the directory entry it names (every folder resolved, a link in its
  last component kept, since a write may replace that entry) and the bound target, all as the
  harness's comparison keys (on Windows without the verbatim prefix and case folded). A `read`
  of a folder is refused with a pointer to `glob`. Keys stay case-insensitive on Windows, the
  harness's own identity; a folder made case-sensitive on Windows is out of scope. A Windows name
  Unicode text cannot hold (an unpaired surrogate) has no identity and is refused.
- **No other discovery root.** The start is refused when `config.json` sets `skills.paths` to
  anything but an empty list, even a folder still empty.
- **A conversation stays in its root.** Continuing a conversation stored under another folder
  (the persona's root was moved since) is refused before anything is resumed.

### 5.4 Which harness tools a persona can have

The tool ceiling of every assistant composition is an allow-list, so a harness tool added later is
absent until someone classifies it. The full list of **harness-native** names, pinned by a test
that fails when the harness registry gains a name not listed here **(default)**:

| Harness tool | In assistant compositions | Why |
| --- | --- | --- |
| `read`, `grep`, `glob`, `write`, `edit` | yes, gated on their bound target (section 5.3), granted to the four conversational built-in personas | the persona's files (product spec 5.2) |
| `skill` | yes, gated at the skill-load point | persona skills |
| `task`, `steer_subagent`, `decide_subagent` | yes, children inherit the root session's allowed set | sub-agents count in the persona's budget (zoom 4, 5.4) |
| `ask` | owner conversations only | in a task session the persona finishes the task `blocked` with its question (zoom 4) |
| `bash` | **by name only**, to no persona by default; in the owner's own conversations | a general shell, neither confined to the folder nor a sandbox; every call goes through the permission flow |
| `fetch` | **by name only**, to no persona by default; in the owner's own conversations | direct network access, the local network included; every call goes through the permission flow |
| `request_secret` | **no**, in every assistant composition | it stores a value in the harness's plain-text secret store; secrets are typed in Administration › Secrets (zoom 6, 6.4) |
| `intent`, `reveal` | **no** | editor tools |
| `project_group_add`, `project_group_remove`, `session_attach`, `session_detach` | **no** | the harness memory register's own tools; a persona's remembered facts are written through `memory_remember` or the page |

**Workflow steps are a separate case.** A `tool` step may call `read`, `grep`, `glob` and `fetch`. An
approved `agent` step may also list `write`, `edit` and `bash`; its approved version is the
permission, and nobody is asked at run time (zoom 6, section 3).

**Persona MCP servers** are HTTP servers or local programs, declared by the owner in
`config/persona-mcp.json` or in Administration › Serveurs MCP. A plain declaration is HTTP without any
credential. A program or an authenticated server is declared through an explicit wrapper: a program's
command starts with an absolute path, and header and environment values name a variable or a secret,
never a value. A program gets a small base environment and its declared variables, and runs with the
service's account.

The first design (2026-12-08) allowed no shell, no `fetch` and HTTP servers only.

### 5.5 Rules for any harness change made for the assistant

- **Additive and off for WithNav.** WithNav's composition keeps every current value; a new field
  defaults to WithNav's behaviour.
- **Tool gate:** compare the WithNav `None` path's outcomes and event order against baseline
  (F9); exercise the assistant policy at the gate points (F1–F8).
- **Provider credential source:** compare provider selection and authentication behavior on
  WithNav's existing credential path with the host source disabled; exercise the assistant
  source with a fake provider and verify transport-only injection and absence from artifacts
  (H1–H2). Both seams remain unverified.
- **Reviewed as a WithNav change**: its own pull request into `develop`, the full checklist of
  `AGENTS.md`, a `CHANGELOG.md` line only if WithNav's behaviour changes, which a seam must not do.
- **Never move a WithNav default for the assistant.** If the assistant needs different behaviour
  (stricter masking, a 12-character minimum for secrets), it implements it on its side.

### 5.6 Points to verify in the harness

**As built.** The last two points hold: a child shares its root's composition and gate, and
`configure_session_actor` installs the host's tools again on resume. The first was settled another
way: a workflow called as a tool waits for the workflow's own allowance, 30 minutes at most, then
answers `running` ([zoom 1, section 7](01-execution-core.md#7-calls-between-personas-and-workflows)).

- **(assumption)** Native registry tools have no generic call deadline (MCP calls do:
  `call_timeout_ms`, 60 s by default), so `call_workflow` is a native engine tool. The root
  watchdog's stall timers must be checked against a long synchronous call; if they would stop the
  session, the host's settings for that watchdog are used, not a new seam.
- **(assumption)** A subagent of a persona session inherits its service's composition, gate
  included (one composition per service, as in `persona_host.rs`).
- **(assumption)** `configure_session_actor` runs on resume as on create, so engine tools are
  installed again after a restart.

## 6. Personas over the harness

**As built.** One session service per persona, not per version: a saved role, model or tool applies to
new conversations at once, a new persona or folder at the next start. `OwnerText` and the refusal of
the bearer token are in service. A task's lock covers the whole turn and is never renewed. There is no
cost ceiling. The rest is the design of 2026-12-08.

- **One service per persona version.** A service applies one composition to all its sessions, and
  a new persona version applies to new sessions only (zoom 3, section 4). On activation the host
  starts the new version's service; the old one takes no new session and stops when its last
  session ends **(default)**. Created personas get their service at run time (zoom 4, section 7).
- **Owner words** enter a session only as `OwnerText`, a type only the host's owner routes can
  build, and only after an **authenticated owner action**: a paired browser session with its CSRF
  header (zoom 10, 3.3), or a Telegram message from the verified owner in the configured group
  (zoom 6, section 4). The API bearer token is **never** enough: it is a machine credential, and an
  injected script holding it must not speak as the owner. A bearer request on a message route gets
  `403 owner_only` (zoom 10's error code for an owner route) before anything is queued. Today's `persona_host.rs` also accepts the bearer; that path is
  removed.
- **Sessions per task** are keyed by (task, lock generation); the host loop around the session
  renews the task lock and stops the session when the lock is lost (zoom 4, section 4).
- **Cost ceiling per task**: the host stops the session when the usage the engine computed passes
  it; one call may overshoot by its own cost **(default)**.
- **Synchronous workflow calls and long waits.** Only the calling task session waits until
  the run ends, including during a card (zoom 1). Card time is excluded from active task
  duration (zoom 4); verify watchdog and lock renewal behavior before shipping. If the session
  dies, the run continues and attaches its result to the task; a repeated request ID returns
  that run, never a second one.

## 7. Where new code goes

**As built.** The list kept up to date is in [ARCHITECTURE.md](../../../ARCHITECTURE.md).

- A wire body (web, input API, N1 frame, extension frame, launcher message): `assistant-api`.
- A rule that decides without I/O (validation, an expression, a transition, a guard rule, a gate
  rule, a time computation): `assistant-core`.
- Anything that reads or writes `engine.db`: `assistant-engine/src/store/`, called by the engine
  module that owns the behaviour.
- A new effect: an `Actuator` implementation that takes a permit; engine-internal effects in the
  engine, effects over a host network client in the host.
- A persona-facing tool: its operation and schema in the engine, its harness adapter in the host's
  `personas/`, its name added to the allow-list test of 5.4.
- A new surface route or Telegram behaviour: the host's `web/` or `telegram/`.
- Anything that executes generated code: never in the engine or host process.
- Test seams (crash points after each commit, clock control): an engine `test-support` feature,
  no-ops without it, following the harness's `session/test_points.rs` convention.

## 8. From today's crate to the engine

**Historical.** This move is done: the invoice runtime and `work.db` are gone. « Today » below means
2026-12-08.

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
| `persona_host.rs`, `persona_mcp.rs`, `gateway/`, `mail/`, `api.rs`, `pairing.rs`, `auth.rs`, `dirs.rs` | stay in the host, adapted to the engine; the bearer no longer reaches owner messages |

Order **(default)**: the new library crates first, with no change to the running binary; the
harness gate as its own pull request; then the host switches to the engine and the invoice runtime
is deleted in the same series; the N1 worker after the zoom 5 trial; the launcher and the broker
after zoom 8 is reviewed.

## 9. Cross-chapter dependencies

**Historical**, 2026-12-08. The status of each chapter is in the [index](README.md).

| Chapter | Proposed contract |
| --- | --- |
| [Execution core](01-execution-core.md) and [dispatcher](04-kanban-and-dispatcher.md) | Synchronous calls stay open through cards; verify native tool deadline, active-time accounting, lock renewal and watchdog behavior. |
| [Storage](02-data-and-storage.md) | Engine owns storage; persona and step histories are separate; bundles are content-addressed. |
| [Definitions](03-definitions.md) | Validation in core, simulation in engine; persona versions map to harness services. |
| [N1](05-code-n0-n1.md) and [N2](08-n2-extensions.md) | N1 trial and target-host launcher probe remain open. No CPython fallback before a passing launcher probe. Engine supplies pipes; launcher owns sandbox teardown. |
| [Rights](06-rights-guard-secrets.md) | Gate narrows harness permissions; no shell, HTTP MCP without vault secrets, trusted provider transport only for vault model keys. |
| [Inputs](07-inputs-and-apis.md) and [surfaces](10-surfaces.md) | Wire DTOs in `assistant-api`; generate TypeScript and OpenAPI in CI. Host owns web, Telegram and settings; only verified owner messages become `OwnerText`. |
| [Workspace map](../../../ARCHITECTURE.md) | Update the crate map when implementation lands. |

## 10. Owner decisions

Taken on 2026-12-08. What became of each:

1. **Release packaging.** Decided: the assistant stays out of WithNav's public releases. **Changed:**
   since 0.10.0 (2026-12-21) each release publishes signed `assistant-<version>` archives beside
   `nav`'s, with the same version. The crates keep `0.1.0` in their manifests. The Nix flake builds
   `nav` and the extension only.
2. **Persona isolation.** Decided: sessions run in the engine process, file tools are confined to the
   persona's folder (outside it, the owner's card in the owner's own conversation, never on the fixed
   floor, 2026-12-10), with no shell and no local program. **Still true:** one process and confined
   file tools. **Changed on 2026-12-12:** the owner may grant a persona `bash`, `fetch` and local MCP
   programs (section 5.4). They are not confined.
3. **Provider keys.** Decided: encrypted in the assistant vault. **Not built:** they are in
   `config/auth.json`, in clear, mode 0600, or come from a systemd credential or the environment.
   [ADR 0033](../../adr/0033-encrypted-secrets-vault.md) defers the move.

## 11. Checks

This is what the design wanted proven on 2026-12-08, not a list of existing tests. H1 and H2 (provider
keys in the vault), J1 to J3 (N2), K2 and K4, W3 (generated TypeScript) and W4 (usage per persona)
have no code to test. H3 changed with section 5.4.

Kind: **build** fails compilation or CI without any test written for the case; **test** is a
test that must exist.

### A. WithNav never depends on the assistant

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| A1 | No non-assistant member depends on an assistant crate, in normal, build or dev edges | CI script: for each of `withnav`, `withnav-harness`, `withnav-provider`, `withnav-client-api`, `withnav-client`, `withnav-client-state`, `withnav-tui`, `instinct-flow`, `cargo tree -p <member> -e normal,build,dev` lists no `assistant` crate | build |
| A2 | No assistant crate depends on the `withnav` root | `cargo tree -p <each assistant crate> -e normal,build,dev` lists no `withnav v` | build |
| A3 | The member list in A1 is complete | the script compares its list with `cargo metadata` workspace members minus the `assistant*` crates and fails on a difference | build |
| A4 | Today's directory rule still holds | existing `dirs.rs` tests: no overlap with WithNav's directories | test |

### B. Same features for WithNav alone and in the workspace

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| B1 | Adding the assistant crates does not change the features WithNav's shared dependencies are built with | CI compares `cargo tree -p withnav -e features` with the subtree of `withnav` in `cargo tree --workspace -e features`; any difference on a dependency both sides use fails. Example: an assistant crate enabling `rusqlite`'s `backup` feature would otherwise change the `rusqlite` that WithNav's tests run against, but not the one `nav` ships with | build |

### C. Engine without the harness; pure crates without I/O

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| C1 | The engine never compiles the harness | `cargo tree -p assistant-engine -e normal` lists no `withnav-harness`, no `axum` | build |
| C2 | `assistant-api` is data only; `assistant-core` does no I/O | their `cargo tree` lists no `tokio`, `reqwest`, `rusqlite`, `axum` | build |
| C3 | The worker and the launcher carry the smallest dependency set | their `cargo tree` lists no `rusqlite`, `reqwest`, engine or harness | build |

### D. SQL only in the store

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| D1 | `rusqlite` types are private to `store/` | engine `clippy.toml` disallows them outside `store/`; `clippy -D warnings` fails on a use elsewhere | build |

### E. No effect without the guard

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| E1 | A permit cannot be built outside the guard, copied or reused | `compile_fail` doctests: construct, clone, use after move | build |
| E2 | Effectful client methods need the actuator module or a permit | `compile_fail` doctest calling `send_message` from the poller | build |

### F. Tool gate policy

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| F1 | The gate is consulted at dispatch exactly once per call that runs | harness test with an allowing, counting gate: gate count equals `PreCall` event count, over every registry tool name and every `ApprovedBy` value (yolo, rule, bypass, flow, validation), plus free reads, temporary writes, MCP, skill and the conversation and memory controls | test |
| F2 | A refusal at each point leaves no trace but the tool error | refusing gate at dispatch, skill load, yield and resume: no pending question, no skill content in the transcript, no child session, no effect record, fake API not called | test |
| F3 | The gate fails closed | gate returning an error; unknown session id; engine port timing out: each refuses | test |
| F4 | The gate only narrows | a deny rule never reaches the dispatch point | test |
| F5 | No persona or step composition is built without a gate | host test over every composition the host builds | test |
| F6 | Persona sessions never run in yolo or bypass | no route sets them; a resumed session reporting either stops the host's start | test |
| F7 | A revocation reaches a running session's next call | revoke between two calls of one turn | test |
| F8 | An `agent` or `llm` step session holds only its declared tools, with the workflow's rights | step declaring one tool calls another; persona lacking the workflow's right | test |
| F9 | Gate `None` leaves WithNav unchanged | event-order snapshots of the harness loop and permission tests, recorded before the seam, compared after; test pinning every field of `HostComposition::withnav()`; WithNav's full suite | test |

### G. Persona files

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| G1 | The floor is refused before any card | the five file tools on `config.json`, `models.json`, a definition, `engine.db`, `withnav.db`, a persona database, WithNav's directories, a credential and the root's skill folder, by name, through a link, a dangling link, `..`, a `glob` pattern and a search reaching them, fresh and resumed: host-policy error, no request, no pending decision, tree unchanged (`persona_files_tests.rs`) | test |
| G2 | Outside the root, the owner decides once; without the owner, refused | owner conversation: card, allow once writes once, reject writes nothing, Always stores no rule; unattended host: refused (`persona_files_tests.rs`, `host_conversations.rs`) | test |
| G3 | The bound target is the one decided and run | recording gate sees the same target at admission and dispatch, none for other tools; a target changed during the decision or while the card waits is refused (`tests/host_composition.rs`) | test |

### H. Secrets

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| H1 | No vault value enters a transcript, tool, event or log | secret-bearing fake API echoing the token: scan persona and step history stores, harness logs, `instinct-calls.jsonl`, events, the web stream | test |
| H2 | A provider key appears only in trusted transport's outgoing authentication header | fake provider records headers; same scan as H1 | test |
| H3 | The tool ceiling matches the allow-list of 5.4 | test over every composition: no `bash`, `fetch`, `request_secret`, `intent`, `reveal` or memory control; a harness tool name missing from the list fails; an MCP server with a `command` is refused | test |

### I. Owner words

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| I1 | Only an authenticated owner action produces `OwnerText` | bearer on each message route: `403 owner_only` and the queue unchanged; paired browser without the CSRF header refused; Telegram message from another member dropped | test |

### J. Generated code outside the engine

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| J1 | A killed N1 worker or an unavailable launcher does not stop the engine | kill a worker mid-run; stop the launcher during an N2 call | test |
| J2 | No sandbox outlives the engine | `SIGKILL` the engine during an invocation; the launcher kills the cgroup | test |
| J3 | An explicit kill and a passed deadline end the sandbox's whole process tree | fork-bombing extension under `pids.max` | test |
| J4 | Before the probe passes, only Monty workers start; the CPython fallback refuses to start without the launcher | start the pool with the probe failed | test |

### K. Sessions under engine limits

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| K1 | Stopping a turn never cuts commit 2 | stop the session while a slow fake actuator works; the effect ends `sent` | test |
| K2 | A synchronous call stays open through a card without blocking other sessions or exhausting the active duration | card answered after 50 minutes under a controlled clock | test |
| K3 | A synchronous call survives the session dying, and a retry with the same request id returns the same run | kill the session mid-call; call again | test |
| K4 | A persona version change starts new sessions on the new service and lets old ones finish | activate v2 during a v1 task session | test |

### Workspace hygiene

| # | Contract | Proof | Kind |
| --- | --- | --- | --- |
| W1 | The workspace still builds and tests on Windows | existing Windows CI job, with the Linux-only crates stubbed | build |
| W2 | Release builds carry no test seam | existing `cargo check --workspace --release` | build |
| W3 | Generated TypeScript and OpenAPI match `assistant-api` | regenerate in CI, fail on diff (with zoom 7) | build |
| W4 | Jev usage is recorded per call; harness-internal decision calls are counted per persona | fake decision server reporting tokens; persona session making flow-checked calls | test |
