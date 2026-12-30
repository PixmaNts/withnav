# Administration: providers, models and role assignments live in one revisioned document

Date: 2026-12-16

Status: Accepted. Specification: [bosco-engine.md](../architecture/bosco-engine.md) §2.2, §4.3, §9 and
story 15.
Related: [0011](0011-layers-models-and-agent-overrides.md) (layers, models, agent overrides).

## Context

Everything an operator needs to point the assistant at a provider already exists, but only as
files written by hand:

- `config/models.json` holds the provider connections (`base_url`, `api_key_env`, `headers`,
  timeouts, `catalog_format`) and the model aliases, each with its upstream id, wire API
  (`chat`, `fim`, `systemone`), bounds, capabilities, effort variants and reasoning-history mode.
- `config/config.json` holds the role assignments (`agents.<role>.model`, `layers.<layer>`,
  `default_agent`).
- `config/auth.json` holds the API keys, one entry per provider, refused unless the file is
  private (0600).

The runtime reads all three at session start (`withnav-harness`, `withnav-provider`), so they cannot
simply be replaced by another store without touching the harness. But an operator cannot add a
provider, change a base URL to reach a proxy (OmniRoute, OpenRouter, a local server), register a
model that the upstream catalogue does not advertise, or assign a decision model from the web app.
Story 15 asks for exactly that, "without editing files or restarting it by hand".

Two further constraints shape the design. A proxy is not a provider: one connection multiplexes
many upstream vendors, model ids carry slashes, and the proxy may fall back to another vendor on
its own. And a key must never leave the machine in a response, a log, an audit row or a chat.

## Decision

- **The files are the document.** Providers and model aliases are in `config/models.json`, the role
  assignments in the keys of `config/config.json` Bosco owns; nothing else holds them (amended
  2026-12-28: a second copy in `engine.db` needed a divergence check and bought nothing). What is
  switched off stays in `models.json` under `off`, which the runtime never reads. The revision a
  write names is a fingerprint of the files, so a change made elsewhere since they were read is
  refused, never overwritten unseen. Both files are written atomically with 0600.
- **The document is validated by the real parser.** The shape and its stable diagnostics at a JSON
  pointer are `bosco-core`'s; the host additionally runs the runtime's `ModelsConfig::parse` and
  assignment resolver before writing, so a document the runtime would refuse is never installed.
- **Keys stay out of the document.** A provider's secret is written with the provider crate's own
  `auth::set_key` into `config/auth.json` (private file, permission-checked), through a route that
  accepts it once and never returns it. Every read path returns `set`/`unset` and the credential's
  source only. Rotating a key on the same connection is an ordinary act and takes effect at once.
  An edit that could send a usable credential (stored key or set environment variable) somewhere it
  was not sent before — another `base_url`, another `api_key_env`, a new connection naming a set
  variable — requires an explicit `confirm_redirect` from the owner; without it the write is
  refused and nothing is materialised.
- **A proxy connection is a provider with a base URL.** Nothing assumes an upstream vendor per
  connection, an alias id without slashes, or a catalogue the operator did not select: model ids
  are opaque strings inside a gateway, discovered models are a suggestion, and a model can be
  registered by hand. Withdrawal of automatic substitution stays the runtime's: WithNav never
  re-routes a request to a model the definition did not name.
- **Assignments are explicit and inherited in one order**: the conversation's own choice, then the
  persona's, then the role's default, then the global default agent. Assignments are checked with
  the session runtime's own resolver before they are saved. There are two decision models: the
  `instinct` layer decides permissions in conversations; `workflow_decision`, kept in `models.json`,
  fills the `decide` steps of new workflow proposals that name no model. A workflow keeps
  the decision model its approved version names, and a model something runs on cannot be removed,
  disabled or switched to another API.
- **Owner only, never the model.** The coordinator may read the administration state (providers,
  models, assignments, health) and never write it. No administrative write is reachable from a
  conversation, a workflow or a tool.

## Consequences

- An operator adds, edits, disables or removes a provider and its models, stores or clears a key,
  and reassigns every role from the web app; the next session and the next run use the change, and
  nothing needs a restart.
- A wrong document is refused before it is written, with a diagnostic naming the field.
- An offline tool or a hand edit works on the very document the page shows.
- Removing a provider or a model that a persona, a role or an approved workflow names is refused
  until those references are cleared, so an approved workflow is never invalidated by an
  administrative edit and a persona is never left unable to start. The refusal names what still runs
  on the model; removing something nothing names stays allowed.
- No budget or price enforcement is added here: prices remain the separate settings section the
  specification describes, and financial budgets stay deprioritised by the owner.

## Notes

- 2026-12-21, owner: no suggestion of a replacement model. « Remplacer par… » opens an empty choice that the
  owner fills.
- 2026-12-21, owner: the search of a model's capabilities on models.dev stays simple. It proposes values, and
  the owner accepts them or not. Nothing is proposed when the catalogue is ambiguous about the model.
- 2026-12-21, owner: cost budgets are postponed; the model gateway handles them.
- 2026-12-30: the coordinator can propose a change of some other settings (`settings_propose`), saved only when
  the owner accepts it. Providers, models, keys and assignments are not among them.
