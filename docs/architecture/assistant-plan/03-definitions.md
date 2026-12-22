# 03 Definitions implementation plan

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 3](../assistant-tech/03-definitions.md), [ADR 0024](../../adr/0024-workflow-modification.md) and [ADR 0026](../../adr/0026-workflow-rollback.md).

## Scope and open decisions

Implements [definitions §§1–10](../assistant-tech/03-definitions.md), product §§4.2–4.9, 5, 6.3, ADR 0017;
storage is ADR 0018. Definitions are canonical reviewed data; unsupported step kinds are rejected, never
executed early. Before M4 only the `test-support` loader can install ordinary definitions; release builds have
no unapproved activation path.

**Zoom 3 spec owner, before M2 coordinator / M7 digest:** a specification amendment must decide built-in install
and release-upgrade authority, including rights/version changes. Do not treat built-ins as silently approved or
design a bypass. M2 coordinator demonstration is blocked until settled. The N0/N1 2026-12-08 trial supports the
Python subset and Monty lead, but owner/ADR decision remains outstanding; no CEL execution was performed.
Proposed dependency candidates for the M1 interface PR are `jsonschema` with external retrieval disabled, and
`serde_json_canonicalizer` after duplicate-key and number checks. Select pinned releases after checking
restricted dependency features, referenced-resource refusal, and RFC 8785 vectors. If either candidate fails,
settle the replacement before landing the corresponding format slice.

## Interfaces and ownership

M1 integrator fixes typed definition/document, diagnostics `{code,path,step_id}`, language version, canonical
bytes and hash; schemas for workflow/input/event-kind; canonicalization rejects duplicate keys before ordinary
JSON parsing and rejects non-integer definition numbers. Validation uses `Z5.1` N0 type/scope checks and exposes
only supported node variants. `assistant-core` owns pure normalization, validation and diff;
`assistant-engine/store/` owns the atomic change/card/grants/activation transaction, no SQL type escapes it.
`Z3.6` adds persona schema and derivation; `Z8.1` owns extension format.

Proposal records target, base, content hash and rights; approval rechecks binding, active base and rights in one
transaction. Workflow modifications then drain before a separate atomic activation/subscription
switch/held-release. Owner edits withdraw obsolete cards; rollback is a new version. Simulation sees timestamped
snapshot + in-memory overlay, fake actuators and real declared models; cost is separate, estimated before and
recomputed at start. Exact operation names are fixed by the integrator, not additional external APIs.

## Ordered PRs

Estimated authored added+deleted lines including tests, ~400 per PR. A suffix depends on its prior sibling; the
package prerequisite column transcribes general §10. Integrator alone changes module roots, step table,
migration order, manifest/lock and cross-domain transaction glue.

| PR / milestone / branch | Paths and done evidence | §10 package prerequisites |
| --- | --- | --- |
| `Z3.1a` M1 `feat/assistant-definition-format` (~350) | `crates/assistant-core/src/definitions/`, schemas: duplicate-aware JSON parse, explicit defaults, RFC vectors, lang; `definition_canonical_hash_equivalence`; required proofs: `definition_duplicate_keys_and_fractional_numbers_rejected`. | `Z9.3` |
| `Z3.1b` M1 `feat/assistant-definition-hashes` (~250) | canonical bytes + SHA-256, embedded prompts/schema/code; `hash_covers_executable_content` | same; after `Z3.1a` |
| `Z3.2a` M1 `feat/assistant-definition-shape` (~350) | shape/unique IDs/outcomes/supported kinds, diagnostics; `validation_counterexamples_have_locations`; required proofs: `unique_and_reserved_step_ids`. | `Z3.1`, `Z5.1` |
| `Z3.2b` M1 `feat/assistant-definition-references` (~400) | lexical scope, types, outputs, call graph, actuator/subscription/limits validation; `queued_call_cycle_is_rejected`; required proofs: `validation_counterexamples_have_locations`. | same; after `Z3.2a` |
| `Z3.6` M2 `feat/assistant-persona-definitions` (~350) | persona schema, derived grants/version pinning; install built-in only under approved amendment; `persona_grants_derive_and_only_narrow` | `Z3.1`, `Z6.2` |
| `Z3.3a` M4 `feat/assistant-definition-proposal` (~350) | `assistant-engine/src/lifecycle/`: validate before proposal, bind target/hash/rights, persist version/card; `invalid_definition_creates_no_card` | `Z3.2`, `Z3.6`, `Z1.8` |
| `Z3.3b` M4 `feat/assistant-definition-approval` (~350) | atomic authenticated consume/base/grants/creation; `concurrent_creations_only_one_applies` | same; after `Z3.3a` |
| `Z3.4a` M6 `feat/assistant-definition-drain` (~400) | edit/stale base/card withdrawal, drain and ordered release, dropped subscriptions reported; `approval_drains_and_releases_ordered`, `approved_removal_revokes_draining`; required proofs: `concurrent_proposals_only_one_applies`, `refused_or_expired_change_keeps_active_workflow`, `removed_subscription_reports_held_event`. | `Z3.3` |
| `Z3.4b` M6 `feat/assistant-definition-evolution` (~350) | caller revalidation, delete refusal, rollback new version, owner edits; `caller_revalidation_and_delete_refusal` | same; after `Z3.4a` |
| `Z3.5` M6 `feat/assistant-definition-diff` (~350) | stable step-id diff, rights delta, affected readers, full and summary model; `rollback_new_version_reports_rights_delta` | `Z3.4` |
| `Z3.7a` M6 `feat/assistant-simulation-overlay` (~400) | `assistant-engine/src/simulation/`: snapshot, overlay, fake effects and event-time clock; `simulation_is_isolated_and_sequential` | `Z3.4`, `Z4.5` |
| `Z3.7b` M6 `feat/assistant-simulation-budget` (~300) | real models, separate budget/estimate/recheck, hash binding; `simulation_estimate_rechecked_at_start` | same; after `Z3.7a` |
| `Z3.8a` M6 `feat/assistant-coordinator-workflow-tools` (220–380) | Engine `lifecycle/coordinator/workflows.rs` and host tool adapter for draft, propose, disable/drain and rollback; `coordinator_workflow_tools_only_propose`. | `Z3.4`, `Z9.6` |
| `Z3.8b` M6 `feat/assistant-coordinator-persona-tools` (200–360) | Engine `lifecycle/coordinator/personas.rs` and scoped adapter files; proposals for personas/rights, start a service for an approved persona at runtime. `coordinator_persona_activation_registers_service`. | `Z3.8a`, `Z6.6` |
| `Z3.8c` M6 `feat/assistant-coordinator-input-secret-tools` (200–380) | Engine `lifecycle/coordinator/{inputs,secrets}.rs` and scoped adapter files; input/event-kind proposals and secret entry handoff. `coordinator_changes_require_owner_card` over all structural tools; source credential signing endpoints remain M7. | `Z3.8a`, `Z3.8b`, `Z6.7` |
| `Z3.9` M6 `feat/assistant-definition-transfer` (~250) | canonical export/import, unchanged no-op, extension web-only; `export_import_unchanged_noop` | `Z3.4` |

Integration checkpoints, not new edges: M4 end-to-end import needs authenticated `Z6.4` and surfaces `Z10.3`; a
long Telegram diff requires `Z10.4`/`Z10.11` by M6. `Z3.2` validates only currently implemented step kinds; each
later executor brings its supported-kind validation and test through the integrator. N1 example checks wait for
`Z5.3`. `Z3.8` coordinates secret cards with `Z6.7`, without importing a later package into early creation.
Snapshot isolation and priced models require `Z4.5` and `Z9.10` at the M6 integration gate.

## Fakes and fixtures

Use duplicate-key, number, default and RFC 8785 golden vectors; mutation fixtures change prompts, schemas, code
and step order. One invalid fixture per §3 validation rule tests diagnostics and no card; include A→B→A queued
cycle. Use V.2 transactional store, authenticated fake card surface and controlled clock. Preserve POC edit
replay input fixtures, translated into **stored extracted fields only**; two receipts against one invoice must
exercise overlay ordering. Simulation uses fake outside actuators but real declared model adapters (scripted
provider in CI), separate budget and a counting cost fake.

## Contract coverage

Source: [zoom 3 §10](../assistant-tech/03-definitions.md#10-checks). Tests are planned. The primary proof closes
the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 01 | Equivalent spellings (key order, defaults filled, whitespace) give the same hash; reordering steps does not | `definition_canonical_hash_equivalence` | unit | M1 | `Z3.1a` | — |
| 02 | Duplicate keys and non-integer numbers are refused | `definition_duplicate_keys_and_fractional_numbers_rejected` | unit | M1 | `Z3.1a` | — |
| 03 | The hash changes when a prompt, schema or N1 code changes | `hash_covers_executable_content` | unit | M1 | `Z3.1b` | — |
| 04 | Step ids are unique; reserved names refused | `unique_and_reserved_step_ids` | unit | M1 | `Z3.2a` | — |
| 05 | Each validation rule refuses its counter-example with code, path and step id | `validation_counterexamples_have_locations` | unit | M1 | `Z3.2b` | require a regression when each new kind is registered |
| 06 | No card is created for an invalid definition | `invalid_definition_creates_no_card` | engine integration | M4 | `Z3.3a` | — |
| 07 | Two proposals on one base: only one applies | `concurrent_proposals_only_one_applies` | engine integration | M6 | `Z3.4a` | M4 creation subset `Z3.3b` |
| 08 | Approval drains: held events wait, card-waiting instances finish, held runs released in order | `approval_drains_and_releases_ordered` | engine integration | M6 | `Z3.4a` | — |
| 09 | A refused or expired card leaves the workflow running unchanged | `refused_or_expired_change_keeps_active_workflow` | engine integration | M6 | `Z3.4a` | — |
| 10 | A held event no longer subscribed is reported | `removed_subscription_reports_held_event` | engine integration | M6 | `Z3.4a` | — |
| 11 | Changing outputs revalidates callers; deleting a called workflow is refused | `caller_revalidation_and_delete_refusal` | engine integration | M6 | `Z3.4b` | — |
| 12 | Rollback creates a new version and shows the rights delta | `rollback_new_version_reports_rights_delta` | engine integration | M6 | `Z3.5` | — |
| 13 | Persona rights derive from the definition; direct revocation may only narrow them | `persona_grants_derive_and_only_narrow` | engine integration | M2 | `Z3.6` | — |
| 14 | Simulation: no effect, task, output, usage or failure-streak change; later events see earlier writes; result bound to the hash | `simulation_is_isolated_and_sequential` | engine integration | M6 | `Z3.7a` | — |
| 15 | A long diff can still be approved on Telegram from its summary | `telegram_long_diff_summary_still_approves` | API | M6 | `Z10.11a` | — |
| 16 | Export then import of an unchanged definition is a no-op | `export_import_unchanged_noop` | engine integration | M6 | `Z3.9` | — |

## Reuse and retirement

Carry `workflow/edit/tests.rs::invalid_or_stale_draft_cannot_modify_active_version_or_grant` as M4/M6 activation
safety; `model_tool_is_workflow_bound_and_produces_review_only` as `coordinator_changes_require_owner_card`;
`draft_survives_restart_replays_real_input_and_leaves_old_reminders_pinned` contributes replay facts and
stale/drain invariants, **not** old rollback-to-existing-version behaviour: new spec requires a new version.
Adapt editor diagnostics (code/path/node id, not-upstream, is-set and fixed-choice checks) to general validator;
audit each diagnostic against equivalent §3 counterexamples. Preserve replay fixtures for M6 before deleting
editor M4; do not preserve scripted extraction or writer-transaction replay. Fixed TOML/invoice structure tests
retire once generic replacement tests pass. The retirement inventory in zoom 9 assigns all suites; the M4
integrator attaches individual replacement evidence before deletion.

## Handoffs and parallel work

`Z3.1` supplies hashes/schemas to `Z1.2`, `Z5.1`, `Z8.1`; `Z3.2` supplies validated step data to `Z1.5` and
`Z5.3`. `Z6.2` provides derived grant transaction and `Z1.8` card record; `Z3.3` supplies approved creation to
`Z10.3`, `Z3.4` supplies lifecycle to `Z6.6`/`Z4.8`, `Z3.5`/`.7`/`.8` supply `Z10.11`. Core validation can run
beside store/engine on disjoint files once shapes are fixed; root registration and all shared transaction
assembly are integrator-owned. Run G1 on every PR and matrix evidence at each gate.
