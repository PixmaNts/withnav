# A source is a built-in HTTP input with an owner-approved N1 transform, not an N2 extension

Date: 2026-12-20

Status: Accepted. Related: [0017](0017-assistant-generic-engine.md),
[0021](0021-n1-worker-monty-supervised-process.md), [0022](0022-transform-step.md),
[0030](0030-seen-keys-across-runs.md). Implemented on `feat/data-sources`.

## Context

The owner's reference scenario watches offers on the web. Some data has no MCP server: a public JSON
feed. The architecture plans N2 extensions for « declare an input, declare a tool », run as isolated
processes (own folder, network only to declared domains through a broker, namespaces, seccomp), and
ADR 0017 keeps N2 disabled until that isolation is verified on the target host; the launcher is a
stub. The campaign's drift review (2026-12-19) asked for one thin, controlled slice: the assistant
proposes a missing connector, the owner reviews its access and approves it, it runs confined, it can
be revoked, and N2 is not declared done because MCP exists.

## Decision

- **A definition kind `source`, stored under its own target kind, accepted as a proposal.** One
  schedule, one fixed `https` URL, an N1 program, one declared event. The proposal shows the exact URL as
  its network access (`net:<origin>` in the rights delta). Approval installs `source.<id>@1`; a later
  version must keep the same event shape, because workflows subscribe to it.
- **The host fetches; the program never has network.** One `GET` per occurrence through a broker:
  resolve once, public addresses only, hostname kept for TLS, no redirect, proxy, cookie or
  credential, 1 MiB, 20 seconds. The body goes to the existing N1 worker, whose code has no network,
  file or environment access and runs under OS resource limits.
- **Revocation is persistent.** The owner stops a source at its generation; nothing fetches it again
  and a result in flight is refused at admission; only a new approval restarts it.
- **Honest scope.** This is a built-in HTTP input with an owner-approved N1 data transform. The host
  performs the fixed GET independently; user code receives data and has no network capability. N1
  provides language-level confinement and OS resource limits, not OS isolation. N2 remains disabled
  pending target-host verification.

## Consequences

- The Coordinator can turn a public JSON feed into events a workflow uses, with the owner's approval
  of the exact address, without running any third-party code with network access.
- Not covered: credentials (an API key), several URLs, pagination, text or HTML bodies, writing
  anywhere: each would need its own decision, and most belong to real N2.
- Tests reach a loopback fake only through a transport compiled for tests; the release binary refuses
  loopback addresses.

## Notes

2026-12-22. N2 is postponed by the owner (2026-12-21), so its host verification has no date.
