# Technical specification 6: rights, guard and secrets

Status: **in service in part**. Written 2026-12-03 as a design; checked against the code of release
0.11.0 on 2026-12-22. Each section starts with « As built », which says what the code allows today
and wins over the design text below it. Product specification: [assistant-engine.md](../assistant-engine.md) (sections
6.3, 7). Storage: [zoom 2](02-data-and-storage.md) (`grant`, `secret`, `card`).

**What this chapter does not promise.** A persona may be granted a general shell (`bash`) and local
MCP programs. Neither is confined: both run with the account the service runs as. The limits on
files apply to the file tools only ([section 3](#3-fixed-floor-and-the-persona-environment)).

## 1. Rights

**As built.**

- A persona's rights are in its definition file, `config/personas/<id>.md`, edited by the owner. They
  are read at each call, not copied into `grant_right` rows.
- A workflow's rights are `grant_right` rows of each approved version: one per tool of a `tool` step
  and one `execute` row per persona allowed to call it.
- Approving a new version does not revoke the rights of the old one: its unfinished runs keep them
  ([ADR 0024](../../adr/0024-workflow-modification.md)).
- The owner withdraws a workflow's right, or an « Always » rule, in Administration › Droits. The
  withdrawal covers every version and applies at the next call. The right comes back only through a
  card that names it.
- The tools of an `agent` step have no row of their own: the approved version is the grant.
- Not built: temporary rights (planned) and N2 rights (postponed).

The design of 2026-12-03 follows.

- **Source of truth**: rights come from **active definitions** (zoom 3). `grant` rows are derived,
  and record their provenance: *definition* (with the version) or *card* (temporary rights).
- **Additions apply at activation, removals at approval.** A proposed version that removes a right
  revokes it as soon as its card is approved, so a draining run of the old version cannot keep
  using it; a right it adds appears only when the new version becomes active.
- **Revocation outside a new version** is the one direct write allowed on `grant`: setting
  `revoked_at`. It only narrows. Revocation is **immediate**: the guard reads current rights at each
  effect.
- **Temporary rights** are granted to a persona only (inside a workflow the actuator must be
  declared anyway), through a card, with either an end date or one exact task. A task-bound right
  ends when that task reaches done, failure or cancelled; it never authorizes another task, never
  survives its task, never revives when the task is reopened; every temporary right has a date cap.
  Expiry is compared by the guard at the moment of the effect, not by a cleanup job.
- **Holders and actors** (product spec 7.2):
  - inside a workflow, the workflow's own rights, read from the run's **pinned version**; the
    caller persona needs only the execute right;
  - a persona's direct tools, checked against the persona's live rights;
  - an agent step uses only the tools declared in that step;
  - an N2 extension's tool is usable by a persona only if **both** the extension allows that
    persona and the persona's definition lists the tool (intersection).
- **Refusals by the guard after a revocation do not count** toward a workflow's three-failure
  invalidation (zoom 1, section 8): one revoke must not invalidate a workflow.

## 2. The guard

**As built.** Three paths, three checks:

| Path | Checked before the call |
| --- | --- |
| `tool` step of a workflow | the version's right, in the transaction that records the call and issues the permit; then the persona's own grant and its written permission rules. What would ask the owner is refused |
| `agent` step of a workflow | the tool is listed in the approved step; file tools stay in the persona's folder; `fetch` needs a written rule for each address; a workflow tool needs the persona's `execute` right. Each call is recorded before it starts. No permission question is asked |
| Persona's conversation or task | the tool gate (the persona's grants, the folder rule, whether the owner is present), then the harness's permission decision |

In the owner's conversation, a permission question becomes a card the owner answers in the web app.
In a turn the owner is not part of, it stops the turn and the task ends `blocked`.

The design of 2026-12-03 follows. One core function that every effect passes through.

- **Engine actuators** can only be called with a **permit**, a value only the guard can create, so a
  forgotten check does not compile.
- **The guard check and commit 1 of the effect (zoom 1) are one transaction**: live rights, expiry,
  claim or lock generation, then the `dispatching` record. The permit is single-use, bound to that
  effect key, and checked again on any retry. A revocation therefore lands either before (refused)
  or after (the effect already dispatching may finish).
- **Direct persona tools** use the assistant tool gate at dispatch (zoom 9). It only
  narrows harness permissions.

```mermaid
flowchart TD
    call["Step or persona<br/>requests an effect"] --> tx
    subgraph tx["One transaction (commit 1)"]
        c1{"Actor holds the right now?<br/>(pinned version inside a workflow)"}
        c2{"Not expired, not revoked?"}
        c3{"Fixed floor respected?"}
        c4{"Lock / claim generation current?"}
        rec["Effect record 'dispatching'<br/>+ single-use permit"]
        c1 -- yes --> c2 -- yes --> c3 -- yes --> c4 -- yes --> rec
    end
    c1 -- no --> refused["refused (recorded)"]
    c2 -- no --> refused
    c3 -- no --> refused
    c4 -- no --> refused
    rec --> inject["Inject secrets"] --> act["Actuator"]
    act --> filter["Mask secret values,<br/>keep declared result fields"] --> back["Result to the step"]
```

## 3. Fixed floor and the persona environment

**As built.** This section replaces the design of 2026-12-03, which allowed no shell and HTTP MCP
servers only. The owner's grants went further on 2026-12-12.

- **File tools** (`read`, `grep`, `glob`, `write`, `edit`) are confined. They never touch a credential
  or a protected folder: the assistant's configuration, definitions, data and backups, and WithNav's.
  Outside the persona's folder they need the owner's card in the owner's own conversation, and are
  refused everywhere else. Details: [zoom 9, section 5.3](09-software-architecture.md#53-the-fixed-floor-of-persona-files).
- **`bash`** may be granted to a persona, by name only; no built-in persona holds it. It starts in the
  persona's folder but is **neither confined to it nor a sandbox**: a command can read, write and
  reach the network as the service's account can. A persona calls it in the owner's own
  conversation only, through the permission flow; a card for it is answered once, never « Always ».
- **`fetch`** may be granted the same way. It reads any http(s) address, the local network included,
  after the same permission flow.
- **An approved `agent` step** may list `bash`, `write`, `edit` and `fetch`. The approval card names
  them and says they can act outside. The approved version is the permission: nobody is asked at run
  time. The file tools stay in the persona's folder and `fetch` follows written rules
  ([ADR 0037](../../adr/0037-workflow-native-tools-and-text.md)); `bash` has no such limit.
- **MCP servers** are HTTP servers or **local programs**. The owner declares them in
  `config/persona-mcp.json` or on the page, which shows a program's exact command and asks for a
  confirmation. A program runs with the service's account.
- **So the fixed floor of the product specification (7.4) holds for the file tools.** It is not a
  limit on `bash` or on a local MCP program. Grant them as you would give access to the account.
- **Generated N2 code** does not exist yet ([zoom 8](08-n2-extensions.md)). N1 programs run in a
  worker process with language-level confinement and resource limits, without system isolation
  ([ADR 0021](../../adr/0021-n1-worker-monty-supervised-process.md)).

## 4. Owner identity and cards

**As built.** In service, with one limit: Telegram answers only the questions of `ask` steps. A
workflow or source proposal, and a persona's permission card, are answered in the web app. A Telegram
button carries the card's id and the choice; it counts only from the owner, in a configured chat.

The design of 2026-12-03 follows.

- **Cards are answered by the owner only**: on Telegram, the owner's user id, a non-bot sender, the
  configured group and topic, the card's message, and the card's 128-bit button token (as the
  current gateway checks); in the web app, the paired browser session. The API bearer token cannot
  answer cards.
- **Expiry is judged when the answer is processed**: a click at minute 59 processed after a polling
  outage at minute 61 is refused. Both surfaces accept an answer only for a pending, unchanged card,
  atomically. Button tokens live in one place (the Telegram tables), referenced by the card.

## 5. Network exposure of the web app

**As built.** The listen address and the public origin are options of `assistant serve` (`--listen`,
`--public-origin`), not settings. The cookie is `Secure` when the public origin is `https`, and the
`Origin` check compares with that origin. There is no trusted-proxy setting: forwarded headers are
never read.

The design of 2026-12-03 follows.

- Listen address and port are settings; the default listens on localhost only. The owner's
  deployment: Tailscale only, behind Traefik for a clean HTTPS URL.
- Settings name the **canonical public origin** (e.g. `https://assistant.example`) and the **trusted
  proxy addresses**. Forwarded headers (`X-Forwarded-For`, `X-Forwarded-Proto`, `X-Forwarded-Host`)
  are used only from a trusted proxy; generated links (secret entry) always use the configured
  origin, never a forwarded host. Traefik is configured to overwrite client-supplied forwarded
  headers.
- The pairing cookie is `HttpOnly` and `SameSite=Strict`, and `Secure` when the request came over
  HTTPS through a trusted proxy (an unconditional `Secure` would break a plain-HTTP listener on the
  tailnet). The `Origin` check compares against the configured origin.

## 6. Secrets

**As built.** The vault is in service since 2026-12-20:
[ADR 0033](../../adr/0033-encrypted-secrets-vault.md) is the reference. It holds the owner's **named
secrets**. Sections 6.1 to 6.4 are the design of 2026-12-03, and differ from the code as noted in each.

### 6.1 Vault key

**As built.** Key delivery, the key-check value and the locked states are in service. A locked vault
is shown on the page and by `assistant health`. Not built: the Telegram message about a locked vault,
and the rotation of the vault key (deferred in ADR 0033).

- **systemd encrypted credentials** (owner, 2026-12-03): the key is delivered to the service by
  systemd from a credential encrypted with the host's key (and the TPM when present). **Fallback**: a
  key file readable only by the service's user, outside the backed-up `cloud_data` space.
- A **key-check value** (a known string encrypted with the key) distinguishes a missing key from a
  wrong one (a database restored on another host).
- Missing or wrong key at startup: the engine starts, everything needing a secret is paused, and the
  owner is told on Telegram. The **Telegram bot token is therefore kept outside the vault**, in the
  service's credentials.
- **Rotation of the vault key**: both keys are provided at service start; re-encryption runs at
  startup before workers start (like migrations), in one transaction, with key ids staged.
  Replacing a provider token (a new API token) is a different operation: an ordinary secret update.

### 6.2 Encryption

**As built.** ChaCha20-Poly1305. The associated data is the length-prefixed name and the key id;
there is no owner in it, because a named secret has no owner.

Authenticated encryption (e.g. XChaCha20-Poly1305) with associated data = the secret's name and
owner, **length-prefixed** (so ("ab","c") and ("a","bc") differ), and the key id.

### 6.3 Use

**As built.**

- A secret is used by name in `config/persona-mcp.json` (`{secret:NAME}`), HTTP headers and program
  environments alike, and for the Telegram token. It has no scope and no expiry date.
- **Provider keys are not in the vault.** Keys typed in Administration are stored in clear in
  `config/auth.json` (mode 0600). A key may also come from a systemd credential or the environment.
- The answers of an MCP server are cleared of the values declared for that server, raw or
  JSON-escaped. Base64, percent-encoded and hexadecimal forms are not recognised, and the other
  values of the vault are not searched for.
- A value may be 1 to 4,096 bytes long: there is no 12-character minimum.

- Models only ever see a secret's **name**.
- **Engine-side injection** is preferred: the engine adds the value to the header or parameter of
  an engine actuator's call.
- **N2** receives no raw credentials: only the broker injects them into the exact guarded
  request. Persona HTTP MCP receives no vault secrets initially. Model provider keys live in
  the vault and reach only trusted provider transport for authentication.
- **Masking**: every output of an actuator, extension or MCP server is filtered before it reaches a
  model, a node result, a log or a trace. The harness's existing redaction is reused (raw values,
  JSON-escaped forms, values split across reads) and extended to base64, percent-encoding and hex
  forms. **All vault values** are masked, not only those in scope of the call. Secrets shorter than
  12 characters are refused at entry (masking a 4-digit PIN would also mask amounts).
- **Masking is not a confidentiality boundary**: it cannot recognise every transformation. For a
  secret-bearing call, the step keeps only the **declared result fields**; raw error text and
  diagnostics stay out of model context and history.

### 6.4 Entry link

**As built.** Not built. The owner types secrets in Administration › Secrets, in a paired browser
([ADR 0031](../../adr/0031-named-secrets.md)). ADR 0033 keeps the link for later.

The one-time secret entry link reuses pairing's random, hashed, single-use token mechanism, with
its own rules: requires a paired browser; bound to (secret name, owner), consumed only by a
successful **POST** of the form (a link
preview fetching the page consumes nothing), Telegram link previews disabled, valid long enough to
fetch a token from a provider (30 minutes). It authorizes exactly that one write, not a login.

Source admission credentials are separate: they authenticate an input producer to the input API
([zoom 7](07-inputs-and-apis.md)); they are not named vault secrets, provider keys, or browser
credentials and cannot authorize owner actions or secret entry.

## 7. Pending owner decisions

None. The withdrawal of a right without a card, proposed here on 2026-12-03, is in service since
2026-12-22 (Administration › Droits). Two points settled on 2026-12-08 were changed later: a shell and
local MCP programs can be granted (section 3), and provider keys are not in the vault (section 6.3).

## 8. Checks

This table lists what the design wanted proven. It is not a list of existing tests: rows on temporary
rights, N2, key rotation, forwarded headers and the entry link have no code to test.

| Contract | Proof |
| --- | --- |
| No engine actuator can be called without a permit | compile-time |
| Revocation lands before commit 1 (refused) or after (the dispatching effect may finish) | revoke on both sides of commit 1 |
| An approved version removing a right revokes it for draining runs | approve a removal while v1 waits for a card |
| An execute-only persona runs a workflow and reads its outputs, never its inputs | invoice workflow, mailbox read attempt |
| A task-bound right never authorizes another task, survives its task or revives | two tasks, reopen |
| N2 tool use requires both declarations | extension allows a persona that does not list the tool, and the reverse |
| Guard refusals after a revocation do not invalidate a workflow | three refused runs |
| Persona tools cannot read service credentials | tool allow-list and resolved folder confinement checks (zoom 9) |
| A secret value never reaches a model, node result, log, trace or backup, in raw, JSON, base64, percent or hex form | fake API echoing the token in each form, split across reads |
| A second persona using the same tool cannot inherit the first one's token | sequential calls with different scopes |
| Only the owner's answer, before expiry at processing time, with the card's token, is accepted | other member, late processing, reused token, bearer token |
| Generated links use the configured origin; forwarded headers trusted only from configured proxies | spoofed forwarded host |
| Missing and wrong vault keys are told apart; secret work pauses; the owner is told | start without key, with another key |
| Key rotation at startup re-encrypts atomically; restart before and after its commit | rotation crash tests |
| A link preview does not consume the secret entry token | GET then POST |
