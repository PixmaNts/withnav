# Administration: providers, models and role assignments live in one revisioned document

Date: 2026-12-16

Status: Accepted. Specification: [10-surfaces.md](../architecture/assistant-tech/10-surfaces.md) §7
(settings) and story 15; [assistant-engine.md](../architecture/assistant-engine.md) §2.2, §4.3, §9.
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

- **One document, revisioned, in `engine.db`, materialised into the files the runtime reads.**
  The administration document (providers, model aliases, role assignments) is stored as two rows of
  the existing `setting` table (`admin.catalogue.v1`, `admin.assignments.v1`), written through the
  existing revision compare-and-swap and audited in `settings_audit`. Every accepted write is
  immediately materialised to `config/models.json` and `config/config.json`, byte for byte what
  the runtime parses, written atomically with 0600. The database is the source of truth; the files
  are its projection, so a hand edit is detected (the materialised bytes no longer match) and
  reported instead of silently winning.
- **First start imports the files.** When no administration document exists, the current
  `models.json` and `config.json` are imported as the initial revision, so an existing home keeps
  every customisation. Import never invents a provider or a model.
- **The document is validated by the real parser.** The engine owns the shape (bounded, closed
  objects, stable diagnostics at a JSON pointer); the `assistant` host additionally runs
  `ModelsConfig::parse` on the materialised catalogue before committing, so a document the
  runtime would refuse can never be stored. Two validators, one acceptance criterion.
- **Keys stay out of the document.** A provider's secret is written with the provider crate's own
  `auth::set_key` into `config/auth.json` (private file, permission-checked), through a route that
  accepts it once and never returns it. Every read path returns `set`/`unset` and the credential's
  source only. Rotating a key on the same connection is an ordinary act and takes effect at once.
  Moving a connection whose key is stored to another `base_url` is the one edit that could send an
  existing secret to another host, so the catalogue write carrying it requires an explicit
  `confirm_redirect` from the owner; without it the write is refused and nothing is materialised.
- **A proxy connection is a provider with a base URL.** Nothing assumes an upstream vendor per
  connection, an alias id without slashes, or a catalogue the operator did not select: model ids
  are opaque strings inside a gateway, discovered models are a suggestion, and a model can be
  registered by hand. Withdrawal of automatic substitution stays the runtime's: WithNav never
  re-routes a request to a model the definition did not name.
- **Assignments are explicit and inherited in one order**: the conversation's own choice, then the
  persona's, then the role's default, then the global default agent. A decision model is a role of
  its own (`layers.instinct`), separate from any conversational model, and a workflow keeps the
  decision model its approved version names.
- **Owner only, never the model.** The coordinator may read the administration state (providers,
  models, assignments, health) and never write it. No administrative write is reachable from a
  conversation, a workflow or a tool.

## Consequences

- An operator adds, edits, disables or removes a provider and its models, stores or clears a key,
  and reassigns every role from the web app; the next session and the next run use the change, and
  nothing needs a restart.
- A wrong document is refused before it is stored, with a diagnostic naming the field; a stored
  document always parses as the runtime's own catalogue.
- The files remain the runtime's input, so an offline tool (or a recovery edit) still works, and a
  divergence between file and database is a visible, reported state rather than a silent fork.
- Removing a provider or a model that a persona, a role or an approved workflow names is refused
  until those references are cleared, so an approved workflow is never invalidated by an
  administrative edit and a persona is never left unable to start. The refusal names what still runs
  on the model; removing something nothing names stays allowed.
- No budget or price enforcement is added here: prices remain the separate settings section the
  specification describes, and financial budgets stay deprioritised by the owner.
