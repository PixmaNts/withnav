# Technical specification 6: rights, guard and secrets

Status: **Proposed**, 2026-12-03, revised after the Astra and Fable reviews; three owner decisions
pending (section 7). Product specification: [assistant-engine.md](../assistant-engine.md) (sections
6.3, 7). Storage: [zoom 2](02-data-and-storage.md) (`grant`, `secret`, `card`).

## 1. Rights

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

One core function that every effect passes through.

- **Engine actuators** can only be called with a **permit**, a value only the guard can create, so a
  forgotten check does not compile.
- **The guard check and commit 1 of the effect (zoom 1) are one transaction**: live rights, expiry,
  claim or lock generation, then the `dispatching` record. The permit is single-use, bound to that
  effect key, and checked again on any retry. A revocation therefore lands either before (refused)
  or after (the effect already dispatching may finish).
- **Harness tools used by personas directly** (read, write, shell...) go through the harness's
  existing per-call authorization; the assistant plugs its rights check into that path, so the same
  rules apply even though those tools do not take a permit.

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

- The fixed floor (product spec 7.4) is enforced by the guard for engine actuators and by process
  isolation for N2 extensions (zoom 8). WithNav's permission floor gives the base list of forbidden
  paths; its policy (which allows reading configuration) is not reused as is.
- **Processes started for personas** (shell commands, MCP servers, extensions) start with a
  **cleared environment** (the harness already does this for MCP servers) and **cannot read the
  engine's credentials directory**: either they run under another system user, or the credentials
  directory is hidden from them. The engine's own bearer token and the vault key are never in a
  child's environment. Whether personas get a shell at all is an owner decision (section 7).

## 4. Owner identity and cards

- **Cards are answered by the owner only**: on Telegram, the owner's user id, a non-bot sender, the
  configured group and topic, the card's message, and the card's 128-bit button token (as the
  current gateway checks); in the web app, the paired browser session. The API bearer token cannot
  answer cards.
- **Expiry is judged when the answer is processed**: a click at minute 59 processed after a polling
  outage at minute 61 is refused. Both surfaces accept an answer only for a pending, unchanged card,
  atomically. Button tokens live in one place (the Telegram tables), referenced by the card.

## 5. Network exposure of the web app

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

### 6.1 Vault key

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

Authenticated encryption (e.g. XChaCha20-Poly1305) with associated data = the secret's name and
owner, **length-prefixed** (so ("ab","c") and ("a","bc") differ), and the key id.

### 6.3 Use

- Models only ever see a secret's **name**.
- **Engine-side injection** is preferred: the engine adds the value to the header or parameter of
  an engine actuator's call.
- **Extensions and MCP servers** receive secrets at spawn, in their environment, so a
  secret-bearing tool process is **started for that call (or that source) and never shared** between
  personas or callers; its process tree is ended afterwards.
- **Masking**: every output of an actuator, extension or MCP server is filtered before it reaches a
  model, a node result, a log or a trace. The harness's existing redaction is reused (raw values,
  JSON-escaped forms, values split across reads) and extended to base64, percent-encoding and hex
  forms. **All vault values** are masked, not only those in scope of the call. Secrets shorter than
  12 characters are refused at entry (masking a 4-digit PIN would also mask amounts).
- **Masking is not a confidentiality boundary**: it cannot recognise every transformation. For a
  secret-bearing call, the step keeps only the **declared result fields**; raw error text and
  diagnostics stay out of model context and history.

### 6.4 Entry link

The one-time secret entry link reuses pairing's random, hashed, single-use token mechanism, with
its own rules: bound to (secret name, owner), consumed only by the **POST** of the form (a link
preview fetching the page consumes nothing), Telegram link previews disabled, valid long enough to
fetch a token from a provider (e.g. 30 minutes). It authorizes exactly that one write, not a login.

## 7. Pending owner decisions

1. **Revoke gesture**: a "revoke" button in the web app that sets `revoked_at` without a card
   (narrowing is safe); restoring a right goes through a card. (proposed)
2. **Shell for personas**: do personas get a shell command tool? If yes, gated like N2 (disabled
   until process isolation is verified on the host). (proposed)
3. **Secret entry link requires a paired browser**: other members of the Telegram group see the
   link and could otherwise plant their own token. (proposed)

## 8. Checks

| Contract | Proof |
| --- | --- |
| No engine actuator can be called without a permit | compile-time |
| Revocation lands before commit 1 (refused) or after (the dispatching effect may finish) | revoke on both sides of commit 1 |
| An approved version removing a right revokes it for draining runs | approve a removal while v1 waits for a card |
| An execute-only persona runs a workflow and reads its outputs, never its inputs | invoice workflow, mailbox read attempt |
| A task-bound right never authorizes another task, survives its task or revives | two tasks, reopen |
| N2 tool use requires both declarations | extension allows a persona that does not list the tool, and the reverse |
| Guard refusals after a revocation do not invalidate a workflow | three refused runs |
| A persona's process cannot read the vault key, the bot token or the engine's bearer token | shell reading the credentials directory and its environment |
| A secret value never reaches a model, node result, log, trace or backup, in raw, JSON, base64, percent or hex form | fake API echoing the token in each form, split across reads |
| A second persona using the same tool cannot inherit the first one's token | sequential calls with different scopes |
| Only the owner's answer, before expiry at processing time, with the card's token, is accepted | other member, late processing, reused token, bearer token |
| Generated links use the configured origin; forwarded headers trusted only from configured proxies | spoofed forwarded host |
| Missing and wrong vault keys are told apart; secret work pauses; the owner is told | start without key, with another key |
| Key rotation at startup re-encrypts atomically; restart before and after its commit | rotation crash tests |
| A link preview does not consume the secret entry token | GET then POST |
