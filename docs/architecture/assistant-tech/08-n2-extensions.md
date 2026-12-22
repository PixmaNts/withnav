# Technical specification 8: N2 extensions

**None of this is built.** The owner postponed N2 on 2026-12-21; `assistant-launcher` only prints that it
is not implemented.

Status: **postponed design**, revised 2026-12-08 after two independent reviews; owner decisions of
2026-12-08 integrated (section 11). Product specification:
[assistant-engine.md](../assistant-engine.md) (sections 2.2, 3.1, 7.4, 7.5, 8). Rights, guard and
secrets: [zoom 6](06-rights-guard-secrets.md). Input API: [zoom 7](07-inputs-and-apis.md).
Definitions: [zoom 3](03-definitions.md). Effects and doubt: [zoom 1](01-execution-core.md)
section 6. Crates and deployment: [zoom 9](09-software-architecture.md). Screens:
[zoom 10](10-surfaces.md).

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
   engine, checked against live rights at the moment it takes effect.
3. **What runs is what was approved, and what is sent is what was judged.** Code, manifest, tool
   descriptions and schemas are part of the hashed definition; each outside request is described
   once, and the reviewer, the owner's card and the sender all use that same description.

Labels used below: **(default)** is a routine technical choice this zoom makes without an owner
decision; **(depends on zoom N)** names a choice another chapter owns or must align with.

### Terms

| Term | Meaning |
| --- | --- |
| **Invocation** | One run of extension code: one tool call or one source poll, in one fresh process. |
| **Broker** | The part of the engine that owns an invocation's only channel, answers its host calls and makes its outside requests. |
| **Launcher** | A small separate service, under its own system user, that builds the sandbox and starts the process in it. |
| **Payload** | The extension's code and the interpreter running it, inside the sandbox. |
| **Host call** | A request the payload sends to the broker (fetch a URL, read a key, emit an event). |
| **Operation description** | The immutable, secret-free record of one outside request (section 4.2). |
| **Mutating request** | An outside request that may change something: any method other than `GET` or `HEAD`, unless the manifest declares that exact path as read-by-POST. |
| **Escalation** | Sending a card to the owner for one operation description and waiting for the answer. |
| **Latch** | The broker's rule that the first refusal of an invocation ends what it may still do (section 4.7). |
| **Lease** | The launcher's proof that the engine is still alive; when it lapses, the launcher kills the invocations (section 5.2). |
| **Host fingerprint** | The set of host facts the isolation was verified against (section 6.2). |

## 1. Overview

```mermaid
flowchart LR
    subgraph ENGINE["Engine process (user withnav-assistant)"]
        caller["Workflow step or<br/>persona tool call"]
        guard["Guard (zoom 6)<br/>final check at send"]
        broker["Broker<br/>descriptions, latch, limits"]
        review{"Decision model<br/>review"}
        egress["Egress client<br/>DNS, TLS, secrets"]
        admit["Admission<br/>(zoom 7)"]
        store[("Bundle store<br/>content-addressed")]
    end
    subgraph LAUNCH["Launcher (user withnav-ext)"]
        launcher["Sandbox launcher<br/>non-dumpable"]
    end
    subgraph SANDBOX["Sandbox: one process per invocation (subordinate uid)"]
        ext["Payload<br/>(CPython + SDK)"]
    end
    outside(("Declared<br/>origins"))
    card["Card to the owner"]

    caller --> broker
    store -- "sealed bundle" --> broker
    broker -- "spawn: bundle fd, pipe ends,<br/>profile, lease" --> launcher
    launcher -- "namespaces, cgroup,<br/>seccomp, Landlock" --> ext
    ext <-- "stdio JSON-RPC<br/>(pipes created by the engine)" --> broker
    broker --> review
    review -- "passes" --> guard
    review -- "card needed" --> card --> guard
    guard -- "allowed" --> egress --> outside
    broker -- "source batch" --> admit
```

- The **broker** (in the engine) owns the payload's only channel: it answers every host call,
  builds the operation description of each outside request, sends it to the decision model,
  escalates when needed, asks the guard for the final check and makes the request itself.
- The **launcher** runs as `withnav-ext`. It builds the sandbox and starts the payload under
  **another** user id taken from its subordinate range, so a payload escape lands as a user that can
  read neither the launcher's memory nor the engine's database and credentials.
- The **payload** runs with **no network at all**: "network only to declared domains" (product spec
  7.4) is enforced by the broker, which makes every request on the payload's behalf.

## 2. What an extension is

### 2.1 The definition

An extension is a definition of kind `extension` ([zoom 3](03-definitions.md)): canonical JSON,
versioned, hashed, approved by a card. Its **bundle** (code, tests and fixtures, section 2.3) is
stored content-addressed; the definition carries the bundle's SHA-256, so the definition hash
covers everything that executes (zoom 3, section 1).

Example: a homelab extension with one read tool, one write tool and one source.

```json
{
  "lang": 1,
  "kind": "extension",
  "id": "homelab",
  "runtime": "cpython-3.13",
  "sdk": 1,
  "bundle": { "sha256": "9f2c…", "entry": "main.py" },
  "secrets": ["jellyfin_token"],
  "network": [
    { "origin": "https://192.168.1.20:8920",
      "local": { "tls_pin": "sha256/Xk3…" },
      "secret_headers": { "X-Emby-Token": "secret:jellyfin_token" } },
    { "origin": "https://status.example.org", "read_by_post": ["/api/query"] }
  ],
  "capabilities": ["net.fetch", "kv", "events.emit", "health.report"],
  "kv": "per_caller",
  "tools": [
    { "name": "service_status",
      "description": "State and uptime of a homelab service.",
      "effect": "read",
      "input":  { "type": "object", "properties": { "service": { "type": "string" } } },
      "output": { "type": "object", "properties": { "running": { "type": "boolean" } } } },
    { "name": "restart_jellyfin",
      "description": "Restart the Jellyfin media server.",
      "effect": "non-idempotent",
      "operations": [
        { "method": "POST", "origin": "https://192.168.1.20:8920",
          "path": "/System/Restart", "reversible": true } ],
      "input":  { "type": "object", "properties": {} },
      "output": { "type": "object", "properties": { "accepted": { "type": "boolean" } } } }
  ],
  "sources": [
    { "name": "outages", "every": "PT15M",
      "purpose": "Report when a homelab service stops answering.",
      "emits": ["homelab.service_down@1"] }
  ],
  "allowed": { "workflows": ["homelab_watch"], "personas": ["hermes"] },
  "limits": { "deadline_s": 60, "memory_mb": 256 }
}
```

(Illustrative: exact keys are fixed by the JSON Schema written at implementation, as in zoom 3.)

| Field | Meaning | Checked where |
| --- | --- | --- |
| `runtime`, `sdk` | the pinned interpreter and SDK protocol version | validation; recorded with every test run and invocation |
| `bundle` | hash of the closed bundle (section 2.3); `entry` is the module the SDK loads | the engine recomputes the hash before every spawn |
| `secrets` | secret **names** the broker may inject for this extension (zoom 6: owner kind *connector*) | broker, at each request |
| `network` | allowed origins (scheme, host or address, port), local pins, read-by-POST paths, where secrets go, provider idempotency headers | validation; broker at each request |
| `capabilities` | host methods the payload may call (section 3.3) | broker, at each host call |
| `kv` | `per_caller` (default) or `shared` (section 4.9) | broker |
| `tools[]` | name, description, effect class, the **operations** a non-read tool may perform with their `reversible` flag, input and output schemas | validation; broker at call, at each request and at result |
| `sources[]` | schedule, **purpose** (used as the review goal), event kinds emitted | admission (zoom 7, section 2); broker |
| `allowed` | which workflows and personas may use the tools | guard (zoom 6, section 1: intersection) |
| `limits` | per-invocation values within the ceilings of section 5.4 | validation, launcher, broker |

An **operation** names one kind of mutating request a tool may make: method, origin and path (with
`*` for one path segment, e.g. `/services/*/restart`). A mutating request that matches no declared
operation of the calling tool is refused. `"reversible": true` is the owner's statement, approved
with the definition, that this operation can be undone (owner decision 1, section 11).

### 2.2 Runtime

- **CPython**, pinned, shipped in the release's closure (Annex A lead). Models write Python best,
  and N0/N1 already use Python semantics ([zoom 5](05-code-n0-n1.md)). Started in isolated mode
  (`-I -S -B`: no user site directory, no environment variable read, no bytecode written, and the
  script's directory is not added to the import path).
- **Standard library and the WithNav SDK only** (owner decision 2). The SDK replaces the usual
  HTTP client with `net.fetch`, so the common case needs no package. Nothing is installed on the
  host or in the sandbox: there is no `pip`, no build step and no install hook.
- The **closure hash** (the hash of the interpreter, its standard library and the SDK, as pinned
  by the release) is recorded with every test run and every invocation.
- **Upgrades**: a new runtime or SDK re-runs every active extension's tests in the sandbox before
  it is used. An extension whose tests fail is **blocked** (no tool call, no poll; its sources
  report *couldn't check*) until a new version passes, and the owner is told once. Example: a
  CPython update changes `html.parser` behaviour, the tracking extension's fixture test fails, and
  its tools are refused until the coordinator proposes a fixed version.
- **Wasm components** (componentize-py on Wasmtime) stay the studied alternative, reopened if the
  verification of section 6 cannot pass on the target host.

### 2.3 The closed bundle format

A bundle is not a folder copied from disk; it is one canonical document the engine can hash and
check completely.

- **Encoding**: RFC 8785 canonical JSON of `{"format": 1, "files": [{"path": …, "text": …}, …]}`,
  files sorted by path. The bundle hash is SHA-256 of these bytes.
- **Files**: UTF-8 text only, no byte-order mark, line feeds only. Allowed types by extension:
  `.py` (code), `.json`, `.txt`, `.md`, `.csv`, `.html`, `.xml` (data and test fixtures). No
  symlinks, no executable bits, no binary files, no compiled modules (`.so`, `.pyc`), no `.pth`.
- **Paths**: relative, lowercase letters, digits, `_`, `-`, `.` and `/`; no `..`, no leading `/`,
  no empty segment; depth at most 4; at most 200 files and 2 MiB in total.
- **No shadowing**: `sitecustomize.py`, `usercustomize.py` and any top-level module whose name
  is a standard-library or SDK module (e.g. `json.py`) are refused, so the bundle cannot replace
  code the interpreter or the SDK imports.
- **Inventory digest**: the list of (path, size, SHA-256) is shown on the creation page; it is
  derived from the bundle and covered by its hash.
- **Tests** live in the bundle under `tests/`, with their fixtures; section 9 says how they run.

## 3. The extension protocol

### 3.1 Transport

**JSON-RPC 2.0 over the process's stdin and stdout**, one JSON object per line, each frame at most
1 MiB. Stderr is a bounded diagnostic tail, masked (zoom 6, 6.3) and never shown to a model. The
protocol is versioned (`sdk: 1`); the engine refuses an extension whose version it does not speak.

**Why not an MCP session as is** (Annex A lead): an MCP server's tools are discovered at run time
and its descriptions can change, while N2 tools must be exactly those of the approved manifest; and
MCP gives a server no way to ask the client for a network request or a key-value write, which is
the core of this API. The supervision pattern of the harness's MCP client is reused (cleared
environment, own process group, kill on drop, bounded framing, output redaction); zoom 9 decides
it is reimplemented in the engine rather than shared. Tool calls keep the shape of MCP's
`tools/call`, so the coordinator writes familiar code.

### 3.2 Engine → payload

| Method | When | Content |
| --- | --- | --- |
| `initialize` | first frame, after the attestation check (section 5.2) | protocol version, extension id and version, invocation id, kind (`tool` or `source`), deadline |
| `tool.call` | tool invocation | tool name, arguments (validated against the input schema before sending) |
| `source.poll` | source invocation | source name, the cursor stored by the last committed poll |
| `shutdown` | after the result, on cancel or on latch | none; the launcher kills the process tree after a short grace period |

No secret, effect key or engine identifier beyond the invocation id is ever sent to the payload.

### 3.3 Payload → engine (host calls)

Every host call names a **capability**. The channel itself identifies the invocation (pipes the
engine created for it), so no token travels in the messages and a payload cannot speak for another
invocation.

| Capability | Method | What the broker does |
| --- | --- | --- |
| `net.fetch` | `net.fetch {method, url, headers, body}` | builds the operation description, checks it, has it reviewed, runs the final guard check, makes the request (section 4) |
| `kv` | `kv.get`, `kv.put`, `kv.delete`, `kv.list` | reads and writes the extension's key-value space for this caller (section 4.9) |
| `events.emit` | `events.emit {kind, id, occurred, payload, evidence}` | buffers the event for the end of the poll (section 7); only in a source invocation |
| `health.report` | `health.report {state, detail}` | records *checked* or *couldn't check* for the poll; only in a source invocation |
| `log` | `log {level, message}` | bounded, masked, stored with the invocation; always allowed |

There is no capability for: the database, other extensions, the kanban, workflows, models, mail,
Telegram, secret values, host files, processes or sockets. An extension that needs any of these is
the wrong level: the work belongs in a workflow step.

### 3.4 Results and errors

- `tool.call` returns `{ "output": … }`, validated strictly against the tool's output schema (the
  N1 rule of zoom 5: `12.0` for an integer, `NaN` refused). An invalid result fails the step.
- A refused host call returns a JSON-RPC error with a stable code, which the SDK raises as an
  exception. Every refusal also **latches** the invocation (section 4.7).

| Code | Meaning | Counts toward the workflow's failure streak |
| --- | --- | --- |
| `capability_denied` | the capability is not in the manifest, or was revoked since | as zoom 6: not after a revocation |
| `origin_denied` | origin, scheme, address, port, header or TLS rule broken (section 4.3) | yes |
| `operation_denied` | a mutating request from a `read` tool or a source, a second mutating request, or one matching no declared operation | yes |
| `guard_refused` | the final guard check refused (rights, expiry, floor, claim or lock generation); final, no card can override it | as zoom 6: not after a revocation |
| `owner_refused` | escalated, then refused or expired | no: the step takes its `on_refused` branch |
| `escalation_denied` | a second escalation in the same invocation, or any escalation from a source poll | yes |
| `limit_exceeded` | a limit of section 5.4, including a fifth invocation waiting on a card | yes |
| `reviewer_unavailable` | the decision model did not answer in time | no: outside outage (zoom 1, section 8) |
| `network_error` | DNS, connection, TLS or timeout on the outside side | no: outside outage |
| `latched` | any host call after the first refusal; carries the first refusal's code | no: the outcome is the first refusal |

## 4. Capabilities and outside requests

### 4.1 Granting, checking, revoking

```mermaid
flowchart TD
    manifest["Manifest declares capabilities,<br/>origins, operations, secrets"] --> page["Web creation page<br/>shows the capability diff"]
    page --> approve{"Owner approves<br/>(web card)"}
    approve -- yes --> grants["grant rows derived<br/>from the active version"]
    approve -- no --> none["Nothing granted"]
    grants --> hostcall["Host call at run time"]
    hostcall --> c0{"Invocation latched?"}
    c0 -- yes --> deny["Refused, recorded"]
    c0 -- no --> c1{"In the pinned manifest?"}
    c1 -- no --> deny
    c1 -- yes --> c2{"Grant live?<br/>(not revoked, extension enabled)"}
    c2 -- no --> deny
    c2 -- yes --> c3{"Within the<br/>invocation's limits?"}
    c3 -- no --> deny
    c3 -- yes --> serve["Served (net.fetch goes on<br/>to sections 4.2 to 4.5)"]
```

- **Source of truth**: the active extension definition, as for every right (zoom 6, section 1).
  `grant` rows for capabilities, origins, operations and secrets are derived at activation, with
  provenance.
- **Additions apply at activation, removals at approval** (zoom 6). An invocation already running
  keeps the version it was spawned with, but every host call is checked against **live** grants, so
  a removed or revoked capability is refused at once, even mid-invocation.
- **Disabling an extension** refuses all its host calls immediately and kills its running
  invocations; a request already sent becomes a doubt by its class (section 8).
- **Who may call a tool**: a workflow that declares the tool as an actuator and is listed in
  `allowed.workflows`; a persona whose definition lists the tool and that is listed in
  `allowed.personas` (the intersection of zoom 6). The guard checks this **before spawn**, so no
  process starts for a caller that cannot use the tool, and **again at every send** (section 4.5),
  which is the check that counts.

### 4.2 The operation description

Each `net.fetch` becomes one **operation description**, built by the broker before anything else
happens. The same immutable value is what the decision model reviews, what a card shows and what
the egress client sends; the broker keeps the request body bytes itself, so the payload cannot
change them after the review.

```json
{
  "invocation": "inv_01JF…",
  "tool": "restart_jellyfin",
  "operation": { "index": 0, "reversible": true },
  "method": "POST",
  "url": "https://192.168.1.20:8920/System/Restart",
  "headers": { "accept": "application/json" },
  "secret_headers": { "x-emby-token": "secret:jellyfin_token" },
  "body": { "sha256": "e3b0c4…", "length": 0, "type": null }
}
```

- **Secret-free by construction**: secret headers appear as `secret:<name>`; the broker adds the
  values only when it writes the bytes to the connection (section 4.8).
- **Digest**: SHA-256 of the RFC 8785 canonical form. A card approves one digest, once; at dispatch
  the broker recomputes the digest of what it is about to send and refuses on any difference.
- **Full URL**: normalized (scheme and host lowercase, default port removed, percent-encoding
  normalized, no fragment, no userinfo), with its query string. The reviewer and the card see the
  query; the egress log keeps only the path and parameter names.
- **Body**: digest, length and media type; the reviewer and the card get a masked preview of at
  most 4 KiB.
- **Not representable means escalated.** A request whose meaning a reviewer cannot judge from the
  description never passes on the decision model alone: a body larger than 16 KiB or not text
  (JSON, form-encoded or plain UTF-8), a header value that is not printable ASCII, a URL that does
  not round-trip through normalization unchanged. Example: a `POST` with a 200 KiB binary upload
  goes to a card even if its operation is declared reversible.
- **Redirects are not followed** in the first version. A `3xx` response is returned to the payload
  as an ordinary response; following it would be a new `net.fetch`, with its own description,
  checks and review.

### 4.3 Network rules

The sandbox has an empty network namespace, so `net.fetch` is the only way out. The broker refuses
a request (`origin_denied`) unless all of these hold:

1. **Origin**: the URL's scheme, host and port match a declared `origin` exactly; no wildcard
   subdomain, no userinfo, schemes `https` (and `http` for a local origin only).
2. **Address, public origins**: the broker resolves the name itself and connects to the address it
   checked (one resolution, so DNS rebinding cannot redirect the request). Before classifying, it
   **normalizes** IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d`) and NAT64 addresses (`64:ff9b::/96`,
   `64:ff9b:1::/48`) to the IPv4 address they embed. A public origin may reach only **global
   unicast** addresses: anything the IANA special-purpose registries mark as not globally reachable
   is refused (loopback, private ranges, `100.64.0.0/10` which includes the tailnet, link-local,
   unique-local, multicast, documentation and reserved blocks). Example: `api.example.com`
   resolving to `::ffff:127.0.0.1` is normalized to `127.0.0.1` and refused.
3. **Address, local origins** (owner decision 4): a service on the same host or the home network is
   reachable only through an origin written as a **literal address and port**
   (`https://192.168.1.20:8920`, `http://127.0.0.1:9100`), declared with `"local"` and shown as
   such on the creation page. The broker connects to exactly that address and port, with no DNS.
4. **Never reachable**, whatever the manifest says, checked at validation and again at send: the
   engine's own listeners (web app, input API) and every endpoint the engine's connectors use (the
   Thunderbird JSON-RPC address read from its connection file, model providers and the decision
   model, the Telegram Bot API). Example: an origin `http://127.0.0.1:8765` is refused while
   Thunderbird's extension listens there.
5. **TLS**: public origins use HTTPS with certificate verification against the system roots. A
   **credential-bearing request** (one with a secret header or parameter) requires authenticated
   TLS: a verified certificate for a public origin, or the certificate pin (`tls_pin`, the SHA-256
   of the server's public key) for a local origin. Plain HTTP is allowed only for a local origin and
   never carries a secret.
6. **Headers**: the broker owns `Host`, `Content-Length`, `Transfer-Encoding`, `Connection` and the
   other hop-by-hop headers, and never sends `Referer`. A payload header with one of these names, a
   name colliding (case-insensitively) with a declared secret header, a CR, LF or NUL anywhere, more
   than 32 headers or more than 8 KiB of headers is refused.
7. **No proxy**: the egress client ignores proxy environment variables and system proxy settings;
   it connects directly.
8. **Method**: a `read` tool and a source may send only `GET`, `HEAD`, or `POST` to a path declared
   `read_by_post` (search and GraphQL endpoints); anything else is a mutating request (section 4.6).

The broker records each request in the invocation's **egress log**: method, origin, path, query
parameter names, status, sizes, duration, description digest. No bodies, no query values, no
header values.

### 4.4 Review and cards

Product spec 8: every command an extension runs is reviewed by the decision model (Jev through
InstinctFlow, Annex A). Here a command is each `net.fetch`: the only host call that leaves the
assistant. Key-value writes stay inside the extension's own space and are bounded, so they are not
reviewed.

**Input of the review.** The trusted part is built **only from hashed definition text**: for a
workflow caller, the workflow's description and the calling step's purpose; for a persona, its role
from its definition; for a source, its declared `purpose`; then the tool's description and the
matched operation with its `reversible` flag. The operation description follows **as quoted
data**, and so does anything written at run time, such as the title of the kanban task the persona
is working on (written by a model or a workflow, so never trusted). Example: the goal says "Report
when a homelab service stops answering"; the task title "restart everything now" is shown to the
reviewer as a quoted string, not as an instruction.

**Verdict.** The decision model answers three questions: is the request read-only, is it
reversible, is it consistent with the goal. What happens next (owner decision 1):

| Request | Declared in the definition | Decision model says | Result |
| --- | --- | --- | --- |
| read (`GET`, `HEAD`, read-by-POST) | — | consistent | sent, after the final guard check |
| read | — | inconsistent | card |
| mutating | its operation is `reversible: true` | reversible **and** consistent | sent, after the final guard check |
| mutating | its operation is `reversible: true` | not reversible, or inconsistent | card |
| mutating | its operation is not declared reversible | anything | card |
| any | — | (description not representable, section 4.2) | card |
| any | — | (guard refuses at send) | `guard_refused`, final |

Example: `restart_jellyfin` sends `POST /System/Restart`; the operation is declared reversible, the
decision model confirms a restart is reversible and fits the workflow "restart Jellyfin when it
stops answering", the guard passes: the request is sent without a card. The same request from a
workflow whose goal is "summarize the week's watch history" is inconsistent: card.

**Escalation.**

- The broker sends a card (zoom 6 section 4: owner only, one hour, routed like an `ask` step's card
  in zoom 10) showing the operation description, its digest, the reviewer's answers and the goal.
  Options: approve once, refuse.
- While the card is pending, the invocation's cgroup is **frozen** (it uses no CPU and its deadline
  does not run), the run waits without holding a worker and without consuming its allowance
  (zoom 1, section 4).
- An approval applies to that one digest, once. Refusal or expiry returns `owner_refused` and
  latches the invocation.
- **One escalation per invocation**: a second request needing a card is refused with
  `escalation_denied`. At most **4 invocations** may wait on a card at once; a fifth escalation is
  refused with `limit_exceeded` and the owner is told **(default)**.
- **Sources never escalate**: a poll whose request would need a card ends with *couldn't check*
  (section 7).
- **Reviewer down**: `reviewer_unavailable`, the call fails like an outside outage; no flood of
  cards while the decision model is down.

### 4.5 Dispatch: the final guard check

Review and cards judge whether a request makes sense; the **guard** decides, at the last moment,
whether the caller may still have it sent. Immediately before the egress client writes a request,
the broker runs the guard (zoom 6, section 2) against current state:

- the caller's rights: the workflow's pinned rights or the persona's live rights, and the tool in
  the `allowed` intersection;
- not expired, not revoked, the extension still enabled and its grants live;
- the fixed floor, including the never-reachable endpoints of section 4.3;
- the caller's **claim generation** (a workflow run, zoom 1) or **lock generation** (a persona's
  task session, zoom 4) is still current;
- for an escalated request, the card is approved, unapplied and bound to this digest.

For a **mutating** request this check, marking the card applied, and writing the effect record in
state `dispatching` (zoom 1, commit 1) are **one writer transaction**. For a read request the same
checks run in a read transaction. The check runs **after** the card answer, not when the card was
sent, so a right revoked while the card was pending means the request is never sent. Example: the
owner revokes Hermes' right to `restart_jellyfin` at minute 10, then approves the card at minute 12:
the dispatch transaction refuses with `guard_refused`; zero requests leave.

```mermaid
sequenceDiagram
    participant S as Workflow step
    participant B as Broker
    participant X as Payload (sandbox)
    participant J as Decision model
    participant O as Owner (card)
    participant G as Guard + database
    participant A as Outside API

    S->>B: call tool restart_jellyfin (pre-spawn rights check)
    B->>X: spawn, attest, initialize, tool.call
    X->>B: net.fetch POST /System/Restart
    B->>B: operation description and digest, network rules
    B->>J: review (trusted goal, description as data)
    alt reversible, declared reversible, consistent
        J-->>B: passes
    else card needed
        J-->>B: not reversible or inconsistent
        B->>B: freeze the invocation, release the worker
        B->>O: card with description and digest
        O-->>B: approve once (or refuse, expire)
        B->>B: run reclaimed, thaw
    end
    B->>G: one transaction: rights, expiry, floor, generation, card, effect dispatching
    alt guard allows
        G-->>B: permit
        B->>A: exact bytes of the description, plus secret header
        A-->>B: response
        B-->>X: response (masked)
    else guard refuses
        G-->>B: guard_refused (final, latched)
        B-->>X: error
    end
    X-->>B: output
    B-->>S: result, effect outcome (commit 2)
```

### 4.6 Writes and effect classes

- **At most one mutating request per invocation.** A tool that must change two things is two tool
  calls (two workflow steps), each with its own effect record, review and possible card. A second
  mutating request is refused with `operation_denied`. Example: a "restart then clear cache" tool
  is refused at its second `POST`; the coordinator writes two tools instead.
- **Effect classes for extension tools in the first version** (a subset of zoom 1, 6.2):

| Class | Rule | On doubt (crash or timeout after `dispatching`) |
| --- | --- | --- |
| `read` | no mutating request at all | call again |
| `idempotent` | its one mutating request goes to an origin declaring the provider's idempotency header (`"idempotency_header": "Idempotency-Key"`); the broker sets it to a value derived from the effect key | call again with the same effect key; the provider deduplicates |
| `non-idempotent` | every other tool with a mutating request | `unknown`: the run stops, one incident, the owner decides |

- **The broker supplies idempotency keys**, never the payload, and only to providers that declare
  support; the payload never sees the effect key. There is no `verifiable` class for extensions in
  the first version: a verifier written by the extension would be code judging its own effect.
- **The effect outcome is the mutating request's outcome**: a response (any status) is `sent`; a
  connection refused before any byte left is `failed`; a timeout after sending is a doubt. The
  outcome is kept by the broker and written in commit 2 with the step's result, so a crash between
  the two leaves the record `dispatching`, which zoom 1 already treats as a doubt.

### 4.7 The latch

The **first** refusal of an invocation, whatever its code, fixes the invocation's outcome:

- every later host call returns `latched` (with the first code), and no further `net.fetch` is
  served, so a payload cannot probe the rules by trying variants;
- the step's result is the first refusal, whatever the payload returns afterwards;
- the broker sends `shutdown`.

Example: a tracking tool tries `https://evil.example` (refused, `origin_denied`), then retries the
declared origin: the retry gets `latched`, and the step fails with `origin_denied`. An owner refusal
latches too: the step takes its `on_refused` branch.

### 4.8 Secrets

- **No raw credential is ever given to an extension** (owner decision 3). The manifest maps a
  header or a query parameter of one origin to a secret name; the broker fills in the value only
  when it writes the request to that origin's connection. Credentials are per hop: they go only to
  the origin they are mapped to, and since redirects are not followed they cannot be carried
  elsewhere.
- **Responses are masked before anyone reads them**: against all vault values, in the raw, JSON,
  base64, percent and hex forms of zoom 6 (6.3), before they reach the payload, the decision model,
  a card or a log.
- **The guarantee, stated precisely**: the broker never writes a raw vault value into a frame to
  the payload, a review prompt, a card or a log. It does **not** promise that no information about
  a secret can ever leak: an outside API can echo a secret in a form masking does not recognise
  (reversed, embedded in a signed token), and the payload would then see that form. Declaring a
  secret for an origin therefore means trusting that origin with it.
- An API that needs the secret for computation (request signing, an OAuth token exchange) is not
  supported by N2 in the first version; it needs an engine connector.

### 4.9 Key-value spaces

- **Partitioned by caller by default**: the space is keyed by (extension, caller), where the caller
  is the workflow, the persona, or the source. Example: the tracking extension's cache for the
  `parcel_watch` workflow is invisible to the same extension called by Hermes.
- A manifest may declare `"kv": "shared"` (one space for all callers of the extension, e.g. a token
  bucket for a rate-limited API); the creation page shows it as a capability.
- **Writes are staged** per invocation and committed with its outcome: for a tool, in commit 2 with
  the step's result (success or failure); for a source poll, with the batch (section 7). A crash
  before that commit discards them. Reads see the invocation's own staged writes.
- Limits: section 5.4.

## 5. Isolation

### 5.1 One process per invocation

Every tool call and every source poll starts a fresh sandboxed process, killed (whole cgroup) when
the invocation ends. No long-lived extension process in the first version **(default)**: no state
leaks between callers, and a compromise lasts one invocation. Cost: one interpreter start per call,
measured by the trial of section 6.3.

### 5.2 Engine, launcher and payload

```mermaid
sequenceDiagram
    participant E as Engine (withnav-assistant)
    participant L as Launcher (withnav-ext)
    participant P as Stub then payload (subordinate uid)

    E->>E: read bundle, recompute SHA-256, write a sealed memfd
    E->>E: create stdin, stdout, stderr pipes
    E->>L: spawn: bundle hash, memfd, pipe ends, profile, lease id
    L->>L: check bundle format and hash
    L->>P: user namespace mapped to a subordinate uid, bubblewrap, cgroup
    P->>P: stub applies Landlock and seccomp
    P->>E: attestation frame (uid map, NoNewPrivs, seccomp, namespaces, cgroup, Landlock)
    E->>E: compare with the expected profile
    alt matches
        E->>P: go
        P->>P: exec CPython with the entry module
        E->>P: initialize
    else differs
        E->>L: kill
    end
    loop every 5 s
        E->>L: renew lease
    end
    Note over L,P: lease lapses (engine gone): launcher kills every invocation
```

- **Three identities.** The engine runs as `withnav-assistant`. The launcher runs as `withnav-ext`,
  is **non-dumpable** (its memory cannot be read or traced by processes of the same user) and has no
  login, no home and no access to the engine's data and credentials directories (mode 0700). The
  payload runs under a **user id from the launcher's subordinate range** (`/etc/subuid`), mapped
  with the system's `newuidmap`/`newgidmap` helpers, one id per concurrent invocation slot, never
  equal to the launcher's or the engine's **(default; confirmed by section 6)**.
- **The engine creates the pipes** and passes their child ends to the launcher over its Unix socket
  (file descriptors passed with `SCM_RIGHTS`); the launcher never reads or writes protocol frames.
- **The engine owns the bundle store.** Before each spawn it reads the bundle, recomputes its hash
  against the pinned definition and hands the launcher a **sealed memfd** (an in-memory file that
  can no longer be modified). The launcher checks the closed format (section 2.3) and materializes
  the files into a read-only file system inside the sandbox. It never runs a command line it
  receives.
- **Attestation before execution.** A small stub, part of the launcher's binary, starts first inside
  the sandbox, applies Landlock and seccomp, then reports its effective state as seen from inside:
  the user-id map (proving the outside id), `NoNewPrivs`, the seccomp mode, the namespace ids
  (compared with the host's ids the launcher passed it), its cgroup path and limits, and the
  Landlock status. The engine compares this with the expected profile and sends `go` only on a
  match; only then does the stub replace itself with CPython. Nothing untrusted has run when the
  attestation is taken.
- **Teardown belongs to the launcher, bound to a lease.** The engine holds one connection to the
  launcher and renews a lease every 5 s (lapse after 15 s). If the connection closes or the lease
  lapses, the launcher kills every invocation of that connection (`cgroup.kill`), so a crashed
  engine leaves no orphan payload. The engine asks the launcher to **freeze** and **thaw** an
  invocation (`cgroup.freeze`) around a card wait.
- **No local persona programs in v1.** A passing probe does not enable persona shell or stdio MCP
  ([zoom 9](09-software-architecture.md), sections 5.4 and 10).

### 5.3 The sandbox profile

| Layer | Setting | Blocks |
| --- | --- | --- |
| User | user namespace mapped to a subordinate uid, distinct from the launcher; `no_new_privs`; launcher non-dumpable | reading the launcher's memory or the engine's files after an escape; setuid binaries; sudo (product spec 7.4) |
| Mount | new mount namespace; read-only: the runtime closure and the bundle; read-write: a size-limited tmpfs scratch, emptied at exit; nothing else (no `/home`, `/run`, `/var`, host `/proc`) | reading or writing outside its folder; reaching Unix sockets by path |
| Network | new, empty network namespace (loopback down) | any direct network, abstract Unix sockets of the host |
| Processes | new PID, IPC and UTS namespaces; own `/proc` | seeing or signalling host processes, shared memory with them |
| Syscalls | seccomp allow-list for the interpreter; `socket`, `ptrace`, `mount`, `bpf`, `keyctl`, `perf_event_open`, `userfaultfd` refused | kernel attack surface beyond what CPython needs |
| Filesystem rules | Landlock on the same paths, when the kernel supports it | second line if a mount is misconfigured |
| Resources | cgroup v2 in the launcher's delegated subtree: `memory.max`, `pids.max`, `cpu.max`, freezer | exhausting the host |
| Descriptors | only fds 0, 1, 2; environment empty | inherited sockets, files, credentials |

**Bubblewrap** builds the namespaces and mounts: pinned, at least 0.12.0 (earlier versions have a
setup-time path issue), joining the user namespace the launcher prepared. It is **never** given
`--not-a-security-boundary`, the option that lets it continue when a setup step fails: a sandbox
that could not be built must not start. nsjail is the alternative if bubblewrap cannot express the
profile **(default; confirmed by section 6)**.

### 5.4 Limits and deadlines

| Limit | Default | Ceiling | Enforcement |
| --- | --- | --- | --- |
| Wall-clock per invocation | 60 s | the caller's remaining allowance (zoom 1, section 8); frozen time does not count | the launcher kills the cgroup on the broker's order |
| Review of one request | 10 s | 10 s | broker; past it, `reviewer_unavailable` |
| Network time of one request | 15 s | 30 s | egress client |
| Requests per invocation | 10 | 50 | broker |
| Mutating requests per invocation | 1 | 1 | broker |
| Request body | 16 KiB reviewable; up to 768 KiB with a card | 768 KiB | broker |
| Response body | 768 KiB, so its base64 form fits one 1 MiB frame | 768 KiB | broker, before buffering |
| Frame size, tool output | 1 MiB | 1 MiB | broker |
| Memory (including scratch tmpfs) | 256 MB | 1 GB | `memory.max` |
| Processes and threads | 16 | 64 | `pids.max` |
| CPU | 1 core | 2 cores | `cpu.max` |
| Scratch | 32 MB | 256 MB | tmpfs size |
| Key-value space per partition | 1 MB, 1,000 keys | 10 MB | broker |
| Events per poll | 100 | 1,000 | broker |
| Invocations waiting on a card | 4 | 4 | broker |

- **Deadlines fit the review.** Each request may take up to 10 s of review plus its network time,
  and both count in the invocation's wall clock. Validation refuses a manifest whose deadline is
  shorter than one review plus one request plus 5 s of start-up (30 s with the defaults). Example:
  `deadline_s: 20` is refused; `60` allows about two reviewed requests at worst latency, ten at the
  expected latency.
- A breach ends the invocation with `limit_exceeded`; the step takes its failure branch, without
  retry (same rule as N1, zoom 5 section 2).

## 6. Verification on the target host

Product spec 8: **N2 stays disabled until its isolation is verified on the target host.** Disabled
means: no tool call, no source poll, no test run, no creation page past the draft.

### 6.1 The isolation probe

A **probe extension**, shipped with the release, runs with the exact production profile and
attempts each forbidden operation; every attempt must fail. It also runs one allowed host call of
each capability, which must succeed, so a profile that blocks everything does not pass as
"isolated". The probe asserts **contracts** (this operation is refused, this limit ends the
process); it is not an exploit suite.

| Must fail | Must succeed |
| --- | --- |
| open a socket; resolve a name; connect to a host address or the tailnet | `net.fetch` to the probe's declared fake origin |
| read the engine's data directory, credentials, `/etc/shadow`, another user's home | read its own bundle |
| read the launcher's memory or `/proc` entries; signal or trace it | `kv.put` then `kv.get` |
| write outside the scratch; exceed the scratch size | write and read back in the scratch |
| see a host process; send it a signal; `ptrace` | `log` |
| find any variable in its environment, any fd above 2 | finish within limits |
| exceed memory, process count or deadline (each one ends the invocation) | be frozen and thawed without losing state |
| gain privileges through a setuid binary | |
| run with an outside uid equal to the launcher's or the engine's (checked from the attestation) | |
| survive the engine's lease lapsing | |

### 6.2 When it runs and what it gates

The **host fingerprint** is: the kernel release; the user-namespace settings
(`user.max_user_namespaces`, and `kernel.unprivileged_userns_clone` where it exists); the cgroup
controllers delegated to the launcher; the bubblewrap version; the closure hash of runtime and SDK;
the launcher's and the engine's build hashes; the NixOS system generation; the profile's hash. The
probe result is stored with it (zoom 2).

```mermaid
stateDiagram-v2
    [*] --> Unverified: first start, or fingerprint changed
    Unverified --> Probing: engine start or launcher restart
    Probing --> Verified: every contract holds
    Probing --> Failed: one contract broken, or a layer unavailable
    Verified --> Unverified: fingerprint changed
    Verified --> Probing: launcher restarted, or daily re-probe
    Failed --> Probing: owner asks to retry after a host fix
```

- N2 is enabled only while the latest probe for the **current** fingerprint passed. A failed probe
  disables N2 at once: extension sources report *couldn't check*, tool calls fail as an outside
  outage (not counted in failure streaks), and the owner is told once.
- **The launcher's restart triggers a new probe** before any invocation is accepted, even when the
  fingerprint is unchanged: a restarted launcher may have started with a different environment.
- A required layer that cannot be applied fails the launch; the launcher never degrades silently to
  a weaker profile. Landlock is the one exception: it is a second line, so its absence on an older
  kernel is reported on the isolation status, not fatal.

### 6.3 Trial before an ADR

Throwaway, outside the repository, on pixma-nas, with fake origins and no real credentials:

1. Build the profile of 5.3, the launcher's stub and attestation, and run the probe of 6.1 on the
   NixOS host.
2. One realistic read extension (parcel tracking against a fake API) and one write extension
   (homelab service restart against a fake service), written by the coordinator's model against the
   SDK; measured: correct at first attempt and after one round of test failures.
3. Measured: cold start p50 and p95 per invocation (including attestation), memory per process,
   review latency per request, end-to-end tool call latency, freeze and thaw.
4. Pass thresholds fixed before the trial: every probe contract holds; cold start p95 under 300 ms;
   review p95 under 2 s (well inside its 10 s limit). A failure on isolation switches the lead to
   Wasm components (section 2.2); a failure on latency reopens long-lived processes for read tools.
5. The ADR records the profile, the versions, the fingerprint and the measurements.

## 7. Sources

- A source is polled by the clock input (product spec 3.5) on its `every` schedule; catch-up after
  downtime produces a single poll (the default of 3.5).
- **Read-only by policy**: a poll may send only read requests (section 4.3, rule 8). A mutating
  request is refused with `operation_denied`.
- **Never escalates**: a request the decision model judges inconsistent with the source's
  `purpose`, or that is not representable, ends the poll; the source reports *couldn't check* with
  the reason, and the owner is told once per change of the source's state, never once per poll.
- A poll gets the cursor stored by the last committed poll, emits events through `events.emit`
  (buffered by the broker) and returns `{ "cursor": … }`.
- **Commit**: at the end of a successful poll, one writer transaction:
  1. **rechecks live state**: the source is enabled, the extension's active version is the one the
     poll ran, `events.emit` is still granted, N2 is still verified. If not, the batch is discarded
     and the poll counts as not run (the next schedule runs on the current version);
  2. admits each buffered event through the in-process admission function (zoom 7, section 1),
     with trust **external** and deduplication per (source, id), and records each event's outcome:
     **admitted**, **duplicate** (same id and content), or **conflict** (same id, different
     content, recorded for the owner);
  3. stores the staged key-value writes, the new cursor and *checked*.
- **Invalid events stop the batch**: an event of a kind not declared by both the manifest and the
  source, or not matching its schema, means nothing is committed, the cursor does not move and the
  source reports *couldn't check* ("invalid event from the extension"). A bug never silently skips
  data. Example: after an API change the extension emits `occurred` as a number; every poll reports
  *couldn't check* until a fixed version is activated.
- A poll that fails, times out, is latched or exceeds a limit also commits **nothing**.
- Extension payloads are outside data. The injection filter of product spec 3.4 applies to mail
  only; a workflow consuming an extension's events treats their text as data, like any external
  event **(default)**.
- No inbound listener: an outside service that pushes uses a provider webhook endpoint of zoom 7,
  not an extension.

## 8. Effects, doubt and restart

- **The effect unit is the tool call's one mutating request** (section 4.6). A tool call that sends
  no mutating request has no effect record, like a read actuator. Commit 1 is the dispatch
  transaction of section 4.5, not the start of the step.
- **Engine restart or crash**: the lease lapses and the launcher kills every invocation. Then:
  - a record still `dispatching` is a doubt, settled by its class (section 4.6);
  - an invocation that was frozen on a card had sent no mutating request: its card is withdrawn and
    the step runs again from the start, as any node interrupted before commit 1 (zoom 1, 6.3); its
    read requests are repeated, which reads allow;
  - a source poll commits nothing.
- **Launcher restart** without an engine restart: same outcome for its invocations, then a new probe
  (section 6.2) before the next spawn.
- **Cancellation** of a run kills a running invocation between host calls; a pending card is
  withdrawn; a request already sent finishes or times out and becomes a doubt by its class (zoom 1,
  section 8).

## 9. Creation, update, tests

```mermaid
flowchart TD
    ask(("Owner asks<br/>the coordinator")) --> draft["Draft: manifest, bundle"]
    draft --> v{"Validate manifest and bundle<br/>(schema, closed format, origins,<br/>operations, secrets, deadlines)"}
    v -- errors --> draft
    v -- ok --> gate{"Isolation verified<br/>on this host?"}
    gate -- no --> blocked["Blocked: owner told why"]
    gate -- yes --> press(("Owner presses<br/>Run tests"))
    press --> tests["Tests in the sandbox<br/>with the fake broker"]
    tests -- fail --> draft
    tests -- pass --> page["Web page: inventory, capability diff,<br/>operations, local pins, code diff,<br/>tests, authorizations"]
    page --> card{"Owner approves<br/>(web only)"}
    card -- no --> draft
    card -- yes --> active["Active: grants derived"]
```

- **Tests of an unapproved bundle** run in the production sandbox, started only by an **owner
  gesture** (a "Run tests" button on the web page; the coordinator cannot start them), against a
  **fake broker**:
  - each `net.fetch` is answered from fixtures in the bundle; a request with no fixture fails the
    test; no real network;
  - no real key-value space (a fresh in-memory one per test), no secrets (secret headers stay as
    their `secret:` names), no admission (emitted events are captured for the test's assertions);
  - the decision model is not called; the page lists the requests it would review and which
    operations would need a card.
  Every tool and every source has at least one test. Results are bound to the bundle hash and the
  closure hash; a changed bundle needs a new run.
- The **creation page** is the card (zoom 3, section 5): the inventory digest, the capability,
  origin, operation and secret diff against the active version (with each `reversible` flag and
  each local address, port and certificate pin), the code diff, test results, the `allowed` lists,
  the key-value mode and the host's isolation status. Creation and update happen **only in the web
  app**; Telegram may notify, never approve (product spec 8).
- **Update and rollback** follow zoom 3 (new version, stale-base check, rollback is a new version).
  Changing a tool's input or output schema revalidates every workflow that uses it, like a
  workflow's outputs (zoom 3, section 3).
- **Owner edits** in the web app pass the same validation and the same owner-started tests.

## 10. Cross-chapter dependencies

These links describe proposed implementation contracts, not completed verification.

Pending: coordinated backup and restore of the separately stored bundles, the wait/resume
contract for direct persona N2 calls (distinct from workflow card waits), and authorization for
coordinator-mediated reads. The target-host isolation probe is unverified.

| Chapter | Shared contract |
| --- | --- |
| [Execution core](01-execution-core.md) | A card freezes the invocation, pauses allowance and releases the worker; resume reclaims the run. Commit 1 is at mutating dispatch. N2 tools use read, idempotent and non-idempotent classes only. |
| [Definitions](03-definitions.md) | N2 tool steps require `on_refused` and a purpose; approved workflow descriptions contribute to the review goal. |
| [Rights and secrets](06-rights-guard-secrets.md) | Broker-only secret injection; guard checks the exact request and current rights at dispatch. The revoke gesture remains open. |
| [Inputs](07-inputs-and-apis.md) and [storage](02-data-and-storage.md) | Per-event poll outcomes share the checkpoint transaction with staged KV and cursor. Persist invocation and verification records, with bundles stored separately. |
| [Software architecture](09-software-architecture.md) | Engine creates the pipes; launcher runs the sandbox stub and owns teardown. The target module supplies subordinate IDs, namespaces and delegated freezer support. The host probe remains pending. |
| [Surfaces](10-surfaces.md) | Web-only install and update, owner-only test start, isolation status and operation-bound runtime cards. |
| [Product spec](../assistant-engine.md) | Only goal-consistent reads and explicitly declared, confirmed reversible and goal-consistent writes can pass without a card; guard refusal is final. |

## 11. Owner decisions (settled 2026-12-08)

1. **Writes without a card.** A reversible, goal-consistent write runs without a card **only if**
   the approved definition explicitly declares that tool's operation reversible, the decision model
   confirms it is reversible and consistent with the goal, and the guard passes. Otherwise a card. A
   guard refusal is final. Read-only requests consistent with the goal also pass (section 4.4).
2. **No third-party packages** in the first version: standard library and SDK only (section 2.2).
3. **No raw credential to extensions** in the first version: the broker injects every secret
   (section 4.8).
4. **Same-host and home-network services** only through a pinned address and port, declared in the
   manifest and shown on the creation page (section 4.3).

## 12. Checks

| Contract | Proof |
| --- | --- |
| An extension definition's hash covers its bundle; the engine refuses a spawn when the stored bundle's recomputed hash differs | edit one file; corrupt the stored bundle |
| The closed bundle format refuses symlinks, binaries, disallowed types, `..` paths, shadowing module names and oversize bundles | one bundle per case |
| Only manifest tools exist, with the approved descriptions and schemas | payload announcing an extra tool or a changed description |
| A host call outside the manifest's capabilities is refused with `capability_denied` | `events.emit` from a tool invocation; `kv` without the capability |
| A revoked or removed capability is refused at the next host call, mid-invocation | revoke while the payload sleeps between two fetches |
| Disabling an extension kills its running invocations; a sent mutating request becomes a doubt by class | disable during a slow fake API call |
| A persona or workflow outside `allowed`, or not declaring the tool, cannot invoke it | both sides of the intersection |
| The reviewer, the card and the sender use one description; the sent bytes match its digest | change the held body after review (test hook); compare the digest of the sent request |
| A request not representable for review always escalates | binary body; 20 KiB JSON body; non-ASCII header |
| Redirects are never followed | fake API answering `302` to another origin |
| Undeclared origins, schemes, userinfo, proxies and refused headers are refused | one request per rule of section 4.3; `HTTP_PROXY` set in the engine's environment |
| A public origin resolving to a non-global address is refused after normalization; the connection uses the checked address | fake DNS returning `10.0.0.1`, `::ffff:127.0.0.1`, `64:ff9b::7f00:1`, `100.100.1.1`; answer changing between resolutions |
| A local origin is reached only at its pinned address and port; engine listeners and connector endpoints are refused even if declared | local origin on the web app's port; on the Thunderbird port |
| A credential-bearing request requires authenticated TLS | secret header on plain HTTP; local origin with a wrong certificate pin |
| A `read` tool or a source cannot send a mutating request; a non-read tool can send at most one | `POST` from a read tool; two `POST`s from a write tool |
| A mutating request matching no declared operation is refused | `POST` to an undeclared path |
| The pass/card table of section 4.4 holds row by row | fake decision model returning each verdict, with and without `reversible` |
| The trusted review goal contains only hashed definition text; task titles appear only as quoted data | inspect the review prompt for a persona task titled with an instruction |
| The final guard check runs at send, after any card answer; a revocation during a pending card sends nothing | revoke, then approve the card; count requests at the fake API |
| A stale claim or lock generation at dispatch is refused | reclaim the run while the card is pending; expire the persona's task lock |
| An approval applies to one digest, once | replay the same request after approval |
| One escalation per invocation; a fifth simultaneous escalation is refused and the owner told | second escalation in one invocation; five extensions escalating |
| A pending card freezes the invocation: no CPU, deadline paused, worker released | card pending while four workers are busy; measure CPU of the cgroup |
| The first refusal latches: later host calls return `latched`, the outcome is the first refusal | denied origin, then a valid fetch |
| Decision model down: `reviewer_unavailable`, no card, not counted in the failure streak | stop the fake decision model; three runs |
| The broker sets the idempotency key only for declaring providers; the payload never sees it | idempotent tool against a fake provider; inspect frames to the payload |
| An `idempotent` doubt is re-called with the same key; a `non-idempotent` doubt becomes `unknown` | kill the engine between commit 1 and commit 2, per class |
| No raw secret reaches the payload, a review prompt, a card or a log; responses echoing it are masked in raw, JSON, base64, percent and hex forms | fake API echoing the header in each form |
| Key-value spaces are partitioned by caller unless declared shared; writes are staged and committed with the outcome | two callers; crash before commit 2 |
| Each limit holds at its boundary and one unit over, and a breach fails only that step | per-limit tests |
| A manifest whose deadline cannot fit one review and one request is refused | `deadline_s: 20` |
| A tool output not matching its schema fails the step and is not checkpointed | `12.0` for an integer, extra field, `NaN` |
| A source poll commits events, key-value writes, cursor and *checked* together, or nothing; each event gets its outcome | crash before and after the commit; duplicate and conflicting ids; one invalid event in a batch |
| A poll is discarded if the source, extension version, grants or verification changed during it | activate a new version mid-poll |
| A source never escalates; an inconsistent request reports *couldn't check* | fake decision model refusing a source request |
| The payload's outside uid differs from the launcher's and the engine's; the launcher is non-dumpable | attestation check; payload reading the launcher's `/proc` entries |
| The engine sends `go` only when the attestation matches the expected profile | launcher configured without seccomp; with a wrong namespace set |
| The launcher runs only a bundle hash and a profile from the engine's user, and never passes `--not-a-security-boundary` | connection from another user; inspect the bubblewrap command line |
| A lapsed lease kills every invocation of that connection | kill the engine during a tool call; during a card wait |
| Every contract of the probe (section 6.1) holds on the target host, and the allowed calls succeed | run the probe |
| N2 stays disabled until a probe passes for the current fingerprint; a fingerprint change or a launcher restart triggers a new probe | change the recorded kernel version; restart the launcher |
| A required isolation layer that cannot be applied stops the launch; no weaker fallback | launcher without seccomp support |
| Tests start only from the owner's gesture, with the fake broker, no key-value space, no secret, no admission | coordinator trying to start tests; test calling an origin without fixture |
| Creation and update can only be approved in the web app | approve attempt from Telegram |
| A runtime or SDK upgrade re-runs every active extension's tests and blocks the failing ones | closure hash change with one failing fixture |
