# Technical specification 6: rights, guard and secrets

Status: **Proposed**, 2026-12-03. Product specification: [assistant-engine.md](../assistant-engine.md)
(sections 6.3, 7). Storage: [zoom 2](02-data-and-storage.md) (`grant`, `secret`, `card`).
Settled with the owner in the technical grill of 2026-12-03.

## 1. Rights

- **Source of truth**: rights come from **active definitions** (zoom 3). Activating a workflow
  writes its input links and actuator rights; activating a persona writes its tool and workflow
  rights. `grant` rows are derived, never edited on their own. Temporary rights (date or end of a
  task) are the only rows created outside a definition, through a card.
- **Revocation is immediate** (owner, 2026-12-03): the guard reads current rights at the moment of
  each effect, so the next effect of a running run is refused and its step takes its failure
  branch. Nothing already done is undone: a sent mail stays sent.
- **Holders and actors** (product spec 7.2): inside a workflow, the workflow's own rights; outside,
  the persona's; an agent step uses only the tools declared in that step.

## 2. The guard

One function in the core that every effect passes through; there is no other way to reach an
actuator. In code, an actuator can only be called with a permit that the guard alone can create,
so a forgotten check does not compile.

```mermaid
flowchart TD
    call["Step or persona<br/>requests an effect"] --> guard["Guard"]
    guard --> c1{"Actor holds the right now?"}
    c1 -- no --> refused["refused (recorded)"]
    c1 -- yes --> c2{"Inside a workflow:<br/>actuator declared?"}
    c2 -- no --> refused
    c2 -- yes --> c3{"Fixed floor respected?<br/>(folder, no sudo, no engine files,<br/>declared domains)"}
    c3 -- no --> refused
    c3 -- yes --> c4{"Lock / claim generation<br/>still current?"}
    c4 -- no --> refused
    c4 -- yes --> permit["Permit + effect record 'dispatching'<br/>(commit 1, zoom 1)"]
    permit --> inject["Inject secrets"] --> act["Actuator"]
    act --> filter["Filter output:<br/>mask secret values"] --> back["Result to the step"]
```

The fixed floor (product spec 7.4) is enforced by the guard for engine actuators, and by process
isolation for N2 extensions (zoom 8). WithNav's existing permission floor (credentials, its own
configuration and databases) is reused as the base list of forbidden paths.

## 3. Owner identity

- **Cards are answered by the owner only** (owner, 2026-12-03): on Telegram, the answer must come
  from the owner's user id in the configured group, through the card's own button token; any other
  member, forwarded message or stale token is ignored. In the web app, the paired browser session.
  This is the current Telegram gateway's behaviour, reused.
- A card's request id is bound to the exact change (zoom 3) and consumed once.

## 4. Network exposure of the web app

- **Configurable** (owner, 2026-12-03): listen address and port are settings; the default listens on
  localhost only.
- The owner's deployment: reachable through **Tailscale only**, behind **Traefik** for a clean URL
  with HTTPS.
- Behind a reverse proxy, the app trusts forwarded headers **only from configured proxy addresses**;
  the pairing cookie is `Secure`, `HttpOnly`, `SameSite=Strict`; state-changing requests carry the
  existing CSRF header.
- The one-time secret entry link (section 5) and N2 creation pages are served by the same app, so
  they are reachable only where the app is.

## 5. Secrets

### 5.1 Vault key

- **systemd encrypted credentials** (owner, 2026-12-03): the key is delivered to the service by
  systemd from a credential encrypted with the host's key (and the TPM when present); copied to
  another machine, it cannot be decrypted. NixOS declares it in the service definition.
- **Fallback**: a key file readable only by the service's user, outside the backed-up `cloud_data`
  space.
- Missing key at startup: the engine starts, everything needing a secret is paused, the owner is
  told (product spec 7.5).

### 5.2 Encryption

Authenticated encryption (e.g. XChaCha20-Poly1305) with the secret's name and owner as associated
data, and a key id for rotation (zoom 2). Rotation re-encrypts every value under the new key in one
transaction.

### 5.3 Use

- Models only ever see a secret's **name**.
- The engine injects the value **at the moment of the call** (owner, 2026-12-03): into the header or
  parameter an engine actuator expects, or into an environment variable of an N2 extension's
  process for that call.
- **Everything an actuator or extension returns is filtered** before it reaches a model, a node
  result, a log or a trace: any secret value in scope is masked. This covers an API echoing a token
  in an error message.
- Entry: in the web app, or through a one-time link sent by the coordinator (pairing's one-time
  token mechanism is reused); never in a chat.

## 6. Checks

| Contract | Proof |
| --- | --- |
| No actuator can be called without a guard permit | compile-time: actuator calls require the permit type |
| A revoked right refuses the next effect of a running run | revoke during a multi-step run |
| Rights rows cannot drift from active definitions | edit a derived grant directly: refused |
| The guard refuses an effect from a stale lock or claim generation | late write after takeover |
| Only the owner's answer, with the card's token, is accepted | other group member, forwarded message, reused token |
| Behind a proxy, forwarded headers are trusted only from configured proxies | spoofed header from elsewhere |
| A secret value never reaches a model, node result, log, trace or backup | distinctive token echoed by a fake API |
| Missing vault key: engine starts, secret-dependent work paused, owner told | start without the credential |
| A secret moved to another owner's row fails to decrypt | swap blobs |
| Key rotation re-encrypts all values atomically | rotate, then read every secret |
