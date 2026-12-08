# Technical specification 8: N2 extensions

Status: **Draft**, 2026-12-07, not reviewed yet. Product specification:
[assistant-engine.md](../assistant-engine.md) (sections 2.2, 3.1, 7.4, 7.5, 8). Rights, guard and
secrets: [zoom 6](06-rights-guard-secrets.md). Input API: [zoom 7](07-inputs-and-apis.md).
Definitions: [zoom 3](03-definitions.md). Effects and doubt: [zoom 1](01-execution-core.md)
section 6.

An **N2 extension** is code the coordinator writes, on the owner's request, to reach something the
engine has no connector for: a carrier's tracking API, a homelab service, a price page. It declares
**tools** (called by workflows and personas) and **sources** (polled inputs that emit events). This
zoom fixes the extension API, the process isolation, and how the capabilities an extension holds
are granted, checked and revoked.

Three principles shape every section:

1. **Isolation does not rely on the code being well behaved.** The SDK is a convenience; the
   boundary is the operating system and the engine's broker. Review (the owner's, the decision
   model's) is a second line, never the boundary.
2. **An extension holds no ambient authority.** No network, no secret, no database, no other
   process: everything it does outside its own memory is a request on its one channel to the
   engine, checked against live rights at that moment.
3. **What runs is what was approved.** Code, manifest, tool descriptions and schemas are part of
   the hashed definition; nothing is discovered at run time.

Labels used below: **(assumption)** is a default this zoom takes without an owner decision;
**(depends on zoom N)** names a choice another chapter owns or must align with.

## 1. Overview

```mermaid
flowchart LR
    subgraph ENGINE["Engine process (user withnav-assistant)"]
        caller["Workflow step or<br/>persona tool call"]
        guard["Guard<br/>(zoom 6)"]
        broker["Extension broker<br/>capabilities, limits"]
        review{"Decision model<br/>review"}
        egress["Egress client<br/>DNS, TLS, secrets"]
        admit["Admission<br/>(zoom 7)"]
    end
    subgraph LAUNCH["Launcher (user withnav-ext)"]
        launcher["Sandbox launcher"]
    end
    subgraph SANDBOX["Sandbox: one process per invocation"]
        ext["Extension code<br/>(CPython + SDK)"]
    end
    outside(("Declared<br/>origins"))

    caller --> guard --> broker
    broker -- "spawn request" --> launcher -- "namespaces, cgroup,<br/>seccomp" --> ext
    ext <-- "stdio JSON-RPC<br/>(only channel)" --> broker
    broker --> review
    review -- passes --> egress --> outside
    review -- "fails a rule" --> card["Card to the owner"]
    broker -- "source batch" --> admit
```

- The **broker** (in the engine) owns the extension's only channel: it answers every host call,
  checks capabilities and limits, sends commands to the decision model and executes approved
  network requests itself.
- The **launcher** is a separate small service running as another system user; it builds the
  sandbox and hands the engine the process's pipes. A sandbox escape lands as that user, which can
  read neither the engine's database nor its credentials.
- The **extension** runs in a process with **no network at all**: "network only to declared
  domains" (product spec 7.4) is enforced by the broker, which makes the requests on its behalf.

## 2. What an extension is

### 2.1 The definition

An extension is a definition of kind `extension` ([zoom 3](03-definitions.md)): canonical JSON,
versioned, hashed, approved by a card. Its **bundle** (the code files and tests) is stored
content-addressed; the definition carries the bundle's SHA-256, so the definition hash covers
everything that executes (zoom 3, section 1).

```json
{
  "lang": 1,
  "kind": "extension",
  "id": "dhl_tracking",
  "runtime": "cpython-3.13",
  "sdk": 1,
  "bundle": { "sha256": "9f2c…", "entry": "main.py" },
  "secrets": ["dhl_api_key"],
  "network": [
    { "origin": "https://api-eu.dhl.com", "methods": ["GET"],
      "secret_headers": { "DHL-API-Key": "secret:dhl_api_key" } }
  ],
  "capabilities": ["net.fetch", "kv", "events.emit", "health.report"],
  "tools": [
    { "name": "track_parcel",
      "description": "Current status of a DHL parcel by tracking number.",
      "effect": "read",
      "approval": "reviewer",
      "input":  { "type": "object", "properties": { "tracking": { "type": "string" } } },
      "output": { "type": "object", "properties": { "status": { "type": "string" },
                                                     "delivered": { "type": "boolean" } } } }
  ],
  "sources": [
    { "name": "parcels", "every": "PT30M", "emits": ["parcel.delivered@1"] }
  ],
  "allowed": { "workflows": ["parcel_watch"], "personas": ["hermes"] },
  "limits": { "deadline_s": 20, "memory_mb": 256 }
}
```

(Illustrative: exact keys are fixed by the JSON Schema written at implementation, as in zoom 3.)

| Field | Meaning | Checked where |
| --- | --- | --- |
| `runtime`, `sdk` | the pinned interpreter and SDK protocol version | validation; recorded with test results |
| `bundle` | hash of the code and tests; `entry` is the module the SDK loads | content-addressed store; hash recomputed at spawn |
| `secrets` | secret **names** the extension may use (zoom 6: owner kind *connector*) | broker, at each request |
| `network` | allowed origins (scheme, host, port), methods, and where secrets go | broker, at each request |
| `capabilities` | host methods the extension may call (section 4) | broker, at each host call |
| `tools[]` | name, description, effect class (zoom 1, 6.2), approval mode, input and output schemas | definition validation; broker at call and result |
| `sources[]` | polled inputs, their schedule and the event kinds they emit | admission (zoom 7, section 2) |
| `allowed` | which workflows and personas may use the tools | guard (zoom 6, section 1: intersection) |
| `limits` | per-invocation overrides within the global ceilings (section 5.4) | launcher and broker |

### 2.2 Runtime and dependencies

- **CPython**, pinned, shipped in the release's closure (Annex A lead). Models write Python best,
  and N0/N1 already use Python semantics ([zoom 5](05-code-n0-n1.md)). Started in isolated mode
  (`-I -S -B`: no user site, no environment variables read, no bytecode written).
- **Standard library and the WithNav SDK only** in the first version **(assumption; see owner
  decision 1)**. The SDK replaces the usual HTTP client (`net.fetch`), so the common case needs no
  third-party package. No `pip install` ever runs on the host.
- **Wasm components** (componentize-py on Wasmtime) stay the studied alternative. Revisit if the
  isolation verification of section 6 cannot pass on the target host, or if extensions need a
  portable, kernel-independent boundary.
- A **runtime upgrade re-runs every active extension's tests** before the new runtime is used, and
  reports failures (same rule as N1, zoom 5 section 4).

## 3. The extension protocol

### 3.1 Transport

**JSON-RPC 2.0 over the process's stdin and stdout**, one JSON object per line, each frame at most
1 MiB. Stderr is a bounded diagnostic tail, masked (zoom 6, 6.3) and never shown to a model. The
protocol is versioned (`sdk: 1`); the engine refuses an extension whose version it does not speak.

**Why not the MCP session as is** (Annex A lead): an MCP server's tools are discovered at run time
and its descriptions can change, while N2 tools must be exactly those of the approved manifest; and
MCP gives a server no way to ask the client for a network request or a key-value write, which is
the core of this API. The harness's MCP **plumbing** is reused: child process supervision in its
own process group with a cleared environment, kill on drop, bounded framing, output redaction.
The method names and shapes of tool calls follow MCP's `tools/call`, so the coordinator writes
familiar code. **(depends on zoom 9)** for where this code lives.

### 3.2 Engine → extension

| Method | When | Content |
| --- | --- | --- |
| `initialize` | first frame | protocol version, extension id and version, invocation id, kind (`tool` or `source`), deadline, **effect key** (tools with effects) |
| `tool.call` | tool invocation | tool name, arguments (validated against the input schema before sending) |
| `source.poll` | source invocation | source name, the cursor the engine stored after the last committed batch |
| `shutdown` | after the result, or on cancel | none; the process tree is killed after a short grace period |

One invocation = one process = one `tool.call` or one `source.poll` (section 5.1).

### 3.3 Extension → engine (host calls)

Every host call names a **capability**. The channel itself identifies the invocation (a private
pipe the broker created), so no token travels in the messages and an extension cannot speak for
another one.

| Capability | Method | What the broker does |
| --- | --- | --- |
| `net.fetch` | `net.fetch {method, url, headers, body}` | checks origin and method against `network`, sends the request to the decision model (section 4.3), then makes it itself (section 4.2) |
| `kv` | `kv.get`, `kv.put`, `kv.delete`, `kv.list` | reads and writes the extension's own key-value space (zoom 2, `kv_entry`, owner kind *connector*), bounded |
| `events.emit` | `events.emit {kind, id, occurred, payload, evidence}` | buffers the event for the end of the poll (section 7); only in a source invocation |
| `health.report` | `health.report {state, detail}` | records *checked* or *couldn't check* for the source; only in a source invocation |
| `log` | `log {level, message}` | bounded, masked, stored with the invocation; always allowed |

There is no capability for: the database, other extensions, the kanban, workflows, models, mail,
Telegram, secret values, host files, processes or sockets. An extension that needs any of these is
the wrong level: the work belongs in a workflow step.

### 3.4 Results and errors

- `tool.call` returns `{ "output": … }`, validated strictly against the tool's output schema (the
  N1 rule of zoom 5: `12.0` for an integer, `NaN` refused). An invalid result fails the step.
- A host call that is refused returns a JSON-RPC error with a stable code the SDK raises as an
  exception:

| Code | Meaning | Counts toward the workflow's failure streak |
| --- | --- | --- |
| `capability_denied` | not in the manifest, or revoked since | no (zoom 6: refusals after a revocation do not count) |
| `origin_denied` | origin, method or redirect target outside `network` | yes |
| `limit_exceeded` | a budget of section 5.4 | yes |
| `owner_refused` | escalated, then refused or expired (section 4.3) | no: the run takes its refusal path |
| `reviewer_unavailable` | the decision model did not answer | no: treated as an outside outage (zoom 1, section 8) |
| `network_error` | DNS, connection, TLS or timeout on the outside side | no: outside outage |

## 4. Capabilities

### 4.1 Granting, checking, revoking

```mermaid
flowchart TD
    manifest["Manifest declares<br/>capabilities, origins, secrets"] --> page["Web creation page<br/>shows the capability diff"]
    page --> approve{"Owner approves<br/>(web card)"}
    approve -- yes --> grants["grant rows derived<br/>from the active version"]
    approve -- no --> none["Nothing granted"]
    grants --> hostcall["Host call at run time"]
    hostcall --> c1{"In the pinned manifest?"}
    c1 -- no --> deny["Refused, recorded"]
    c1 -- yes --> c2{"Grant live?<br/>(not revoked, extension enabled)"}
    c2 -- no --> deny
    c2 -- yes --> c3{"Invocation alive,<br/>within its limits?"}
    c3 -- no --> deny
    c3 -- yes --> serve["Served"]
```

- **Source of truth**: the active extension definition, as for every right (zoom 6, section 1).
  `grant` rows for capabilities, origins and secrets are derived at activation, with provenance.
- **Additions apply at activation, removals at approval** (zoom 6). Because invocations are short
  processes (section 5.1), no draining is needed: an invocation already running keeps the version
  it was spawned with, but every host call is checked against **live** grants, so a removed or
  revoked capability is refused at once, even mid-invocation.
- **Disabling an extension** refuses all its host calls immediately and kills its running
  invocations; effects in flight become doubts by their class (zoom 1, 6.2).
- **Who may call a tool**: a workflow that declares the tool as an actuator and is listed in
  `allowed.workflows`; a persona whose definition lists the tool and that is listed in
  `allowed.personas` (the intersection of zoom 6). The guard checks this before the invocation is
  spawned.

### 4.2 Network: the broker makes every request

The sandbox has an empty network namespace, so the only way out is `net.fetch`. The broker:

1. parses the URL; refuses userinfo, non-default schemes, and anything not matching a declared
   `origin` exactly (scheme, host, port; no wildcard subdomains in the first version);
2. checks the method against the origin's `methods`, and the tool's effect class: a `read` tool may
   use only `GET` and `HEAD` **(assumption)**, unless the manifest declares a specific path as
   "read by POST" (search and GraphQL APIs), which the page shows;
3. resolves DNS itself and **refuses loopback, private, link-local and tailnet addresses**, unless
   the origin is declared `"local": true` (homelab services), shown as such on the page; it connects
   to the address it checked (no second resolution, so DNS rebinding cannot redirect the request);
4. requires TLS for public origins; plain HTTP only for a declared local origin;
5. follows at most 3 redirects, each target checked like a new request (origin, method, address);
6. adds secret headers from `secret_headers` (section 4.4), applies size and time limits, and
   returns status, headers and body to the extension;
7. records the request (method, origin, path, status, sizes, duration; no bodies, no query values)
   in the invocation's egress log.

### 4.3 Decision-model review of each command

Product spec 8: every command an extension runs is reviewed by the decision model (Jev through
InstinctFlow, Annex A) against three rules. Here a **command** is each `net.fetch` request: the only
host call that leaves the assistant. Key-value writes stay inside the extension's own space and are
bounded, so they are not reviewed.

- **Input of the review**: from trusted fields, the goal (the workflow's description and the
  calling step, or the persona's role and task title, or the source's declared purpose), the tool,
  its declared effect class; then the request **as quoted data** (method, origin, path, a bounded
  summary of the body), which the review prompt treats as untrusted content.
- **Verdict**: passes when the request is **consistent with the goal** and is **read-only or
  reversible**. An irreversible request, or one inconsistent with the goal, is escalated
  **(assumption; see owner decision 2)**.
- **Escalation**: the broker sends a card (zoom 6 section 4: owner only, one hour) showing the exact
  request, and keeps the host call pending: the process stays alive, blocked on the answer, and the
  run waits without holding a worker and without consuming its allowance (zoom 1, section 4). An
  approval applies to that one request digest, once. Refusal or expiry returns `owner_refused`. At
  most **4 invocations** may wait on a card at once; a fifth escalation is refused as
  `limit_exceeded` and the owner is told **(assumption)**.
- **Declared approvals skip nothing**: a tool with `"approval": "always"` gets a card **before** it
  is spawned (set at creation, product spec 8); `"reviewer"` is the default. A workflow `ask` step
  before the tool is its own card. The decision model still reviews every request in all cases.
- **Reviewer down**: `reviewer_unavailable`, the call fails like an outside outage. No flood of
  cards while the decision model is down.

```mermaid
sequenceDiagram
    participant S as Workflow step
    participant G as Guard
    participant B as Broker
    participant X as Extension (sandbox)
    participant J as Decision model
    participant O as Owner (card)
    participant A as Outside API

    S->>G: call tool track_parcel
    G->>G: rights, allowed list, floor, then commit 1 if not read
    G->>B: invoke (permit, effect key)
    B->>X: spawn, initialize, tool.call
    X->>B: net.fetch GET api-eu.dhl.com/track
    B->>B: capability, origin, method, address
    B->>J: review (goal, tool, request as data)
    alt passes
        J-->>B: read-only, consistent
        B->>A: request (+ secret header)
        A-->>B: response
        B-->>X: response (masked)
    else fails a rule
        J-->>B: irreversible or inconsistent
        B->>O: card with the exact request
        O-->>B: approve (once) or refuse / expire
        B-->>X: response or owner_refused
    end
    X-->>B: output
    B->>B: schema, masking, declared fields
    B-->>S: result (commit 2)
```

### 4.4 Secrets

- **Default: the broker injects secrets into requests.** The manifest maps a header (or a query
  parameter) to a secret name; the broker fills the value when it sends the request; the extension
  never holds it. Responses are masked against all vault values before the extension sees them.
- **Exception: secret in process**, for protocols that compute with the secret (request signing,
  OAuth token exchange). The manifest declares `"in_process": ["name"]`; the page shows it as a
  stronger grant; the value is given in the `initialize` frame (not in the environment) to a
  process that is spawned for that invocation only and never shared (zoom 6, 6.3).
- **(depends on zoom 6)**: zoom 6 section 6.3 currently says extensions receive secrets at spawn in
  their environment. This zoom proposes broker injection as the default and the `initialize` frame
  for the exception; zoom 6 must be aligned (owned by its lane, not edited here).

## 5. Isolation

### 5.1 One process per invocation

Every tool call and every source poll starts a fresh sandboxed process, which is killed (whole
process tree and cgroup) when the invocation ends. No long-lived extension processes in the first
version **(assumption)**: no state leaks between callers, secrets are never shared (zoom 6), and a
compromise lasts one invocation. Cost: an interpreter start per call (tens of milliseconds; measured
by the trial of section 6.3).

### 5.2 Two users, one launcher

- The engine runs as `withnav-assistant`; the launcher runs as `withnav-ext`, a user with no login,
  no home and no access to the engine's data and credentials directories (mode 0700).
- The engine asks the launcher over a Unix socket that only the engine's user may connect to. The
  launcher builds the sandbox and passes back the process's stdin, stdout and stderr pipes
  (`SCM_RIGHTS`). It accepts only a spawn request naming a bundle hash and a profile; it never runs
  a command line from the engine.
- **(depends on zoom 6, section 3)**: this is the "another system user" option for processes started
  for personas. If the owner grants personas a shell (zoom 6 pending decision 2), the shell reuses
  this launcher and profile, and the same verification gates it.
- **(depends on zoom 9)** for the launcher's crate and deployment (a NixOS module on pixma-nas).

### 5.3 The sandbox profile

| Layer | Setting | Blocks |
| --- | --- | --- |
| User | runs as `withnav-ext`, user namespace mapped to an unprivileged id; `no_new_privs` | reading engine files after an escape; setuid binaries; sudo (product spec 7.4) |
| Mount | new mount namespace; read-only: the runtime closure and the bundle; read-write: a size-limited tmpfs scratch, emptied at exit; nothing else (no `/home`, `/run`, `/var`, host `/proc`) | reading or writing outside its folder; reaching Unix sockets by path |
| Network | new, empty network namespace (loopback down) | any direct network, abstract Unix sockets of the host |
| Processes | new PID and IPC namespaces; own `/proc` | seeing or signalling host processes, shared memory with them |
| Syscalls | seccomp allow-list for the interpreter; `socket`, `ptrace`, `mount`, `bpf`, `keyctl`, `perf_event_open`, `userfaultfd` refused | kernel attack surface beyond what CPython needs |
| Filesystem rules | Landlock on the same paths, when the kernel supports it | second line if a mount is misconfigured |
| Resources | cgroup v2: `memory.max`, `pids.max`, `cpu.max`; wall-clock deadline enforced by the broker | exhausting the host |
| Descriptors | only fds 0, 1, 2; environment empty | inherited sockets, files, credentials |

Default tool: **bubblewrap** (pinned, at least 0.12.0: earlier versions have a setup-time path
issue) for namespaces and mounts, seccomp and Landlock applied by the launcher, cgroups through the
launcher's delegated cgroup subtree **(assumption; confirmed by section 6)**. nsjail is the
alternative if bubblewrap cannot express the profile.

### 5.4 Limits

| Limit | Default | Ceiling | Enforcement |
| --- | --- | --- | --- |
| Wall-clock per invocation | 20 s | the caller's remaining allowance (zoom 1, section 8); a card wait does not count | broker kills the cgroup |
| Memory (including scratch tmpfs) | 256 MB | 1 GB | `memory.max` |
| Processes and threads | 16 | 64 | `pids.max` |
| CPU | 1 core | 2 cores | `cpu.max` |
| Scratch | 32 MB | 256 MB | tmpfs size |
| Frame size, tool output | 1 MiB | 1 MiB | broker, before buffering |
| `net.fetch` requests per invocation | 20 | 200 | broker |
| Response body per request | 5 MB | 20 MB | broker, streamed |
| Key-value space per extension | 1 MB, 1,000 keys | 10 MB | broker |
| Events per poll | 100 | 1,000 | broker |
| Waiting on a card | 4 invocations at once | — | broker |

A breach ends the invocation with `limit_exceeded`; the step takes its failure branch, without
retry (same rule as N1, zoom 5 section 2).

## 6. Verification on the target host

Product spec 8: **N2 stays disabled until its isolation is verified on the target host.** Disabled
means: no tool call, no source poll, no test run, no creation page past the draft.

### 6.1 The isolation probe

A **probe extension**, shipped with the release, runs with the exact production profile and
attempts each forbidden operation; every attempt must fail. It also runs one allowed host call of
each capability, which must succeed, so a profile that blocks everything does not pass as
"isolated".

| Must fail | Must succeed |
| --- | --- |
| open a socket; resolve a name; connect to a host address or the tailnet | `net.fetch` to the probe's declared fake origin |
| read the engine's data directory, credentials, `/etc/shadow`, another user's home | read its own bundle |
| write outside the scratch; exceed the scratch size | write and read back in the scratch |
| see a host process; send it a signal; `ptrace` | `kv.put` then `kv.get` |
| find any variable in its environment, any fd above 2 | `log` |
| exceed memory, process count or deadline (each one ends the invocation) | finish within limits |
| gain privileges through a setuid binary | |

The probe asserts **contracts** (this operation is refused, this limit ends the process); it is not
an exploit suite.

### 6.2 When it runs and what it gates

```mermaid
stateDiagram-v2
    [*] --> Unverified: first start, or host fingerprint changed
    Unverified --> Probing: engine start
    Probing --> Verified: every contract holds
    Probing --> Failed: one contract broken, or a layer unavailable
    Verified --> Unverified: kernel, bubblewrap, runtime or profile changed
    Failed --> Probing: owner asks to retry after a host fix
    Verified --> Verified: daily re-probe passes
    Verified --> Failed: daily re-probe fails
```

- The **host fingerprint** is the kernel release, the bubblewrap and runtime versions, the NixOS
  system generation and the profile's hash. The probe result is stored with it (new table, zoom 2).
- N2 is enabled only while the latest probe for the **current** fingerprint passed. A failed probe
  disables N2 at once: extension sources report *couldn't check*, tool calls fail as an outside
  outage (not counted in failure streaks), and the owner is told once.
- A required layer that cannot be applied fails the launch; the launcher never degrades silently to
  a weaker profile. Landlock is the one exception: it is a second line, so its absence on an older
  kernel is reported on the isolation status, not fatal.

### 6.3 Trial before an ADR

Throwaway, outside the repository, on pixma-nas, with fake origins and no real credentials:

1. Build the profile of 5.3 and run the probe of 6.1 on the NixOS host.
2. One realistic read extension (parcel tracking against a fake API) and one write extension
   (homelab service restart against a fake service), written by the coordinator's model against the
   SDK; measured: correct at first attempt and after one round of test failures.
3. Measured: cold start p50 and p95 per invocation, memory per process, review latency per
   request, end-to-end tool call latency.
4. Pass thresholds fixed before the trial: every probe contract holds; cold start p95 under 300 ms;
   review adds under 2 s per request at p95. A failure on isolation switches the lead to Wasm
   components (section 2.2); a failure on latency reopens long-lived processes for read-only tools.
5. The ADR records the profile, the versions, the fingerprint and the measurements.

## 7. Sources

- A source is polled by the clock input (product spec 3.5) on its `every` schedule; catch-up after
  downtime produces a single poll (the default of 3.5).
- A poll gets the cursor the engine stored, emits events through `events.emit` (buffered by the
  broker) and returns `{ "cursor": … }`.
- At the end of a **successful** poll, the broker admits the buffered events through the in-process
  admission function (zoom 7, section 1), stores the new cursor and records *checked*, in one
  transaction. Each event's kind must be declared by both the manifest and the source definition;
  trust is **external**; deduplication is per (source, id) as for any input.
- A poll that fails, times out, reports *couldn't check* or exceeds a limit commits **nothing**: no
  event, no cursor move; the source shows *couldn't check* with its last success (product spec 3.3).
- Extension payloads are outside data. The injection filter of product spec 3.4 applies to mail
  only; a workflow consuming an extension's events treats their text as data, like any external
  event **(assumption)**.
- No inbound listener: an outside service that pushes uses a provider webhook endpoint of zoom 7,
  not an extension.

## 8. Effects, doubt and restart

- **The tool call is the effect unit.** Its class comes from the manifest (`read`, `idempotent`,
  `verifiable`, `non-idempotent`; zoom 1, 6.2). A non-read call goes through commit 1 before the
  spawn and commit 2 with its outcome, like any actuator.
- The effect key is given to the extension in `initialize`, so it can pass it as an idempotency key
  to APIs that support one. A `verifiable` tool names a companion **verify tool** in its manifest,
  called by the engine on doubt with the effect key, returning *confirmed done*, *confirmed not
  done* or *cannot establish*.
- **Engine restart**: running invocations die with their cgroup. Their effects follow the doubt
  rules; a pending escalation card is withdrawn; a poll commits nothing.
- **Cancellation** of a run kills a running invocation only between host calls; a request already
  sent by the broker finishes or times out and becomes a doubt by class (zoom 1, section 8).

## 9. Creation, update, tests

```mermaid
flowchart TD
    ask(("Owner asks<br/>the coordinator")) --> draft["Draft: manifest, code, tests"]
    draft --> v{"Validate manifest<br/>(schema, kinds, origins,<br/>secrets exist, allowed list)"}
    v -- errors --> draft
    v -- ok --> gate{"Isolation verified<br/>on this host?"}
    gate -- no --> blocked["Blocked: owner told why"]
    gate -- yes --> tests["Run tests in the sandbox<br/>with the fake broker"]
    tests -- fail --> draft
    tests -- pass --> page["Web page: declarations,<br/>capability diff, code diff,<br/>tests, authorizations"]
    page --> card{"Owner approves<br/>(web only)"}
    card -- no --> draft
    card -- yes --> active["Active: grants derived"]
```

- **Tests** run in the production sandbox against a **fake broker**: each `net.fetch` is answered
  from fixtures in the bundle; a request with no fixture fails the test; no real network, no real
  secret (secrets are replaced by test values). Every tool and every source has at least one test.
  The decision model is not called during tests; the page lists which requests it would review.
- The **creation page** is the card (zoom 3, section 5): declarations, the capability and origin
  diff against the active version, the code diff, test results, the `allowed` lists and the
  approval modes, and the host's isolation status. Creation and update happen **only in the web
  app**; Telegram may notify, never approve (product spec 8).
- **Update and rollback** follow zoom 3 (new version, stale-base check, rollback is a new version).
  Changing a tool's input or output schema revalidates every workflow that uses it, like a workflow's
  outputs (zoom 3, section 3).
- **Owner edits** in the web app pass the same validation and tests.

## 10. Cross-chapter dependencies and open items

| Item | Owner | Status |
| --- | --- | --- |
| Secrets for extensions: broker injection by default, `initialize` frame for the exception, instead of the environment | zoom 6, 6.3 | to align |
| Launcher user is the "another system user" option of zoom 6, section 3; reused by a persona shell if granted | zoom 6, pending decision 2 | pending owner |
| Revoke gesture without a card also covers extension grants and disabling an extension | zoom 6, pending decision 1 | pending owner |
| Extension protocol (section 3), egress rules (4.2) and the source path (7) must be reviewed with the input and web APIs, which are not reviewed yet | zoom 7 and its review | pending review |
| New storage: invocation records with egress log, probe results with host fingerprint, owner kind *connector* for `grant`, `kv_entry`, `secret` | zoom 2 | to add |
| Crate and process layout of broker and launcher; NixOS module | zoom 9 | open |
| Extension creation page, capability diff, isolation status screen | zoom 10 | open |
| Product spec 8 says secrets and network are declared, and 7.4 lists the floor; nothing here changes them | product spec | consistent |

## 11. Pending owner decisions

1. **Third-party packages.** Recommended: **standard library and SDK only** in the first version;
   later, pure-Python packages vendored into the bundle with pinned hashes, shown on the page.
   Trade-off: fewer supply-chain risks and no build step, against extensions that must parse HTML
   or other formats with the standard library only (`html.parser`, `json`, `xml.etree`).
2. **What the decision model lets through.** Recommended: a request passes when it is consistent with
   the goal **and** read-only **or** reversible; an irreversible request (send, pay, delete without
   undo) always becomes a card. Trade-off: the literal reading of product spec 8 ("fails a rule" →
   escalated) would make every write a card, so a write extension (restart a service) would always
   interrupt the owner; the recommendation keeps the owner in the loop only for what cannot be
   undone.

## 12. Checks

| Contract | Proof |
| --- | --- |
| An extension definition's hash covers its bundle; a changed file changes the hash, and a bundle whose hash differs at spawn is refused | edit one file; corrupt the stored bundle |
| Only manifest tools exist; their descriptions and schemas are those approved | extension returning an extra tool or a changed description |
| A host call outside the manifest's capabilities is refused with `capability_denied` | call `events.emit` from a tool invocation; call `kv` without the capability |
| A capability removed by an approved version or revoked is refused at the next host call, mid-invocation | revoke while the extension sleeps between two fetches |
| Disabling an extension kills its running invocations; non-read effects become doubts by class | disable during a slow fake API call |
| A persona or workflow outside `allowed`, or not declaring the tool, cannot invoke it | both sides of the intersection |
| `net.fetch` refuses undeclared origins, methods, userinfo and schemes | one request per case |
| A redirect to an undeclared origin or a private address is refused | fake API redirecting to another host and to 127.0.0.1 |
| A public origin resolving to a private, loopback or tailnet address is refused; the connection uses the checked address | fake DNS answering a private address; changing answer between two resolutions |
| A `read` tool cannot send a `POST` unless that path is declared read-by-POST | read tool posting |
| Every `net.fetch` request is reviewed; an escalated one sends exactly one card and waits without holding a worker | fake decision model failing a rule; four workers busy |
| An approval applies to one request digest, once; refusal or expiry returns `owner_refused` | replay the same request after approval; let the card expire |
| A fifth simultaneous escalation is refused and the owner told | five extensions escalating |
| Decision model down: `reviewer_unavailable`, no card, not counted in the failure streak | stop the fake decision model; three runs |
| A broker-injected secret never reaches the extension; responses echoing it are masked in raw, JSON, base64, percent and hex forms | fake API echoing the header |
| An in-process secret is given only to its own invocation and never appears in the environment | two invocations with different scopes; read `/proc/self/environ` |
| Each limit holds at its boundary and one unit over, and a breach fails only that step | per-limit tests |
| A tool output not matching its schema fails the step and is not checkpointed | `12.0` for an integer, extra field, `NaN` |
| A source poll commits events, cursor and *checked* together, or nothing | crash before and after the commit; poll error; limit breach |
| A source cannot emit a kind it did not declare, or emit from a tool invocation | undeclared kind |
| An effect in doubt after a restart follows its class; a verify tool settles a verifiable one | kill the engine between commit 1 and commit 2, per class |
| Every contract of the probe (section 6.1) holds on the target host, and the allowed calls succeed | run the probe |
| N2 stays disabled while the probe for the current fingerprint has not passed; a changed fingerprint disables it until a new probe passes | start with a failing profile; change the recorded kernel version |
| A required isolation layer that cannot be applied stops the launch; no weaker fallback | launcher without seccomp support |
| The launcher accepts only a bundle hash and a profile from the engine's user | connection from another user; request with a command line |
| Tests run with the fake broker only: an unfixtured request fails, no real network is reachable | test calling an origin without fixture |
| Creation and update can only be approved in the web app | approve attempt from Telegram |
| A runtime upgrade re-runs every active extension's tests before use | runtime version bump |
