# Plan 06: rights, guard and secrets

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 6](../assistant-tech/06-rights-guard-secrets.md) and [ADR 0033](../../adr/0033-encrypted-secrets-vault.md).

## Scope and open decisions

Implements technical specification 06 §§1–6, 8; product §§6.3 and 7, ADRs 0017/0018. A no-card revoke gesture
remains the owner's decision before M6; restoring rights always requires a card. `web_fetch` stays absent
pending its policy. The credential-source seam is new, not existing; S3 only read portions and did not establish
all runtime guarantees. Define a hermetic key-provider seam to test absent/wrong keys without systemd; host
systemd credential delivery still needs the M8 host gate. Secret scanning must cover `engine.db` including WAL
and backups, persona conversation stores and folders, browser DB, logs, traces, request/response captures, UI
evidence and archive copies; exclude the injected secret's intentional authenticated outbound transport and
protected key credential itself from a false assertion that a secret never exists in memory or on the intended
wire. Avoid storing the known scan value in evidence.

## Interfaces and ownership

`GuardDecision(snapshot, actor, requested_effect, now, generation)` is pure; engine transaction owns live reads,
`dispatching` and an unforgeable, effect-bound single-use `Permit`. Definition lifecycle owns grant
derivation/removal transaction, as agreed with integrator; never expose SQL types across store boundary. Gate
policy narrows, never widens harness permission, and checks resolved target. Vault returns scoped use-only
secret handles, redacts across chunk boundaries and filters declared result fields. Token API binds `(name,
owner)` and consumes with the successful write. Integrator owns migration reservation, roots, cross-domain
transactions and wiring.

## Ordered PRs

Authored additions + deletions including tests, excluding generated files; target ~400 max. §10 prerequisites
are explicit; later checkpoints are not additional scheduling edges.

| PR / milestone / estimate / branch | Scope, interfaces, dependencies and done evidence |
| --- | --- |
| `Z6.1` M1 ~330 `feat/assistant-guard-policy` | `crates/assistant-core/src/guard/`; depends `Z9.3`. Snapshot decision, floor, actor/version/expiry table; `guard_floor_and_actor_matrix` passes. |
| `Z6.2a` M1 ~370 `feat/assistant-guard-permit` | `crates/assistant-engine/src/guard/`, pure decisions consumed from core, opaque engine `Permit`, crate-private constructor restricted to the integrator-owned dispatch transaction; depends `Z6.1`, `Z2.2`. `permit_constructor_clone_and_reuse_do_not_compile`; `revoke_around_commit_one` verifies the store transaction with a recording fake; full actual effect proof in `Z1.4c`. |
| `Z6.2b` M1 ~300 `feat/assistant-grant-provenance` | guard/grant files after `Z6.2a`; derive version-provenanced grants, live revocation and output-only read interface. `grant_provenance_and_revoke` passes. Full persona proof waits for `Z9.6` checkpoint in M2. |
| `Z6.3a` M2 230–380 `feat/assistant-persona-file-floor` | Host `personas/gate/files.rs` and pure core resolved-path checks; depends `Z9.5`, `Z6.2`. `persona_file_tools_refuse_resolved_targets_outside_root`, `persona_gate_narrows_permission_flow_allow` and `persona_credential_floor_and_resolved_paths` exercise actual harness targets with test fixture compositions. |
| `Z6.3b` M2 240–390 `feat/assistant-persona-live-tool-policy` | Host `personas/gate/policy.rs` and pure core gate policy after `Z6.3a`. Pin allow-list; deny shell, local MCP, `request_secret`, unresolved `web_fetch`. `tool_gate_refuses_error_timeout_and_unknown_session`, `revocation_blocks_next_call_in_same_turn`; use minimal fixture composition here, leaving all-production-composition coverage to `Z9.6a`/`Z9.10b`. |
| `Z6.4` M4 ~350 `feat/assistant-owner-exposure` | host `web/security/` only; defines owner authentication/processing-time rules, consumed by Telegram inbound and both card adapters; depends `Z10.1`, `Z1.8`. `configured_origin_trusted_proxy` passes; full cross-surface identity in `Z10.3a`; cookie flags, CSRF and missing Origin denied. Full surfaces `Z10.3` integration checkpoint. |
| `Z6.5a` M5 ~390 `feat/assistant-vault-crypto` | engine `vault/` and reserved store migration; depends `Z2.2`. AEAD with length-prefixed name/owner and key id; `secret_binding_rejects_different_owner`, `vault_missing_wrong_key_notice` and `vault_rotation_crash_atomic` pass. |
| `Z6.5b` M5 ~380 `feat/assistant-secret-masking` | core `masking/`, engine `vault/`, after `Z6.5a`; all-vault forms including streaming boundaries; scoped value use, field allow-list, `scoped_secret_no_cross_persona` and `secret_forms_absent_from_engine_artifacts`; provider/entry integration and all M5 artifact scans run in `V.4d`, before first real key. Backup evidence extends the same scan in M7. |
| `Z6.7` M5 ~260 `feat/assistant-secret-entry-token` | engine `vault/entry/` transaction and endpoint-independent token API; depends `Z6.5`. Thirty-minute token hashed and bound to name/owner, authenticated browser; `secret_entry_token_consume_and_write_are_atomic` proves failure leaves the token usable; `Z10.7a` owns GET/POST e2e proof. |
| `Z6.6` M6 ~350 `feat/assistant-temporary-grants` | engine `guard/temporary/`; depends `Z3.4`. Task and date caps; `temporary_grant_task_lifecycle` proves two tasks, finish, reopen and expiry. Revoke UI remains blocked pending owner's decision, not implied by this PR. |

## Fakes and fixtures

`V.2` writer crash points, controllable clock, recording actuator and fake provider; test key-source fixture,
ephemeral encrypted database, fresh deterministic owners/tasks and split echo streams in every specified
encoding. Fake source credentials remain separate from owner bearer and browser sessions. Host test verifies
real systemd credentials; CI seam does not prove host deployment.

## Contract coverage

Source: [zoom 6 §8](../assistant-tech/06-rights-guard-secrets.md#8-checks). Tests are planned. The primary proof
closes the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 06-01 | No engine actuator can be called without a permit | `actuator_requires_permit` | build | M1 | `Z1.4a` | — |
| 06-02 | Revocation lands before commit 1 (refused) or after (the dispatching effect may finish) | `revoke_around_commit_one` | engine integration | M1 | `Z6.2a` | — |
| 06-03 | An approved version removing a right revokes it for draining runs | `approved_removal_revokes_draining` | engine integration | M6 | `Z3.4a` | — |
| 06-04 | An execute-only persona runs a workflow and reads its outputs, never its inputs | `execute_only_outputs_not_inputs` | host integration | M2 | `Z9.6d` | — |
| 06-05 | A task-bound right never authorizes another task, survives its task or revives | `temporary_grant_task_lifecycle` | engine integration | M6 | `Z6.6` | — |
| 06-06 | N2 tool use requires both declarations | `broker_caller_intersection` | engine integration | M9 | `Z8.3a` | — |
| 06-07 | Guard refusals after a revocation do not invalidate a workflow | `revoked_refusal_never_increments_streak` | engine integration | M1 | `Z1.6a` | — |
| 06-08 | Persona tools cannot read service credentials | `persona_credential_floor_and_resolved_paths` | host integration | M2 | `Z6.3a` | — |
| 06-09 | A secret value never reaches a model, node result, log, trace or backup, in raw, JSON, base64, percent or hex form | `backup_secret_forms_absent_end_to_end` | engine integration | M7 | `Z2.4b` | M5 `secret_forms_absent_from_engine_artifacts` and integrated canary are prerequisites |
| 06-10 | A second persona using the same tool cannot inherit the first one's token | `scoped_secret_no_cross_persona` | engine integration | M5 | `Z6.5b` | — |
| 06-11 | Only the owner's answer, before expiry at processing time, with the card's token, is accepted | `owner_card_identity_and_deadline` | API | M4 | `Z10.3a` | — |
| 06-12 | Generated links use the configured origin; forwarded headers trusted only from configured proxies | `configured_origin_trusted_proxy` | API | M4 | `Z6.4` | — |
| 06-13 | Missing and wrong vault keys are told apart; secret work pauses; the owner is told | `vault_missing_wrong_key_notice` | engine integration | M5 | `Z6.5a` | — |
| 06-14 | Key rotation at startup re-encrypts atomically; restart before and after its commit | `vault_rotation_crash_atomic` | engine integration | M5 | `Z6.5a` | — |
| 06-15 | A link preview does not consume the secret entry token | `secret_entry_consumes_only_valid_once` | API | M5 | `Z10.7a` | — |

## Reuse and retirement

Carry `workflow/mandate.rs` authenticated owner and exact-version logic into guard/lifecycle, not its storage
coupling. `crates/assistant/tests/pairing.rs` tests `exchange_rejects_foreign_origin_and_used_code`,
`cookie_writes_require_csrf_header_and_matching_origin_but_bearer_does_not` are retained/adapted by web security
and `Z10.1`; 06-11 adds card-specific proof, not a substitute. Harness secret redaction is a pattern/reuse
subject to seam review; its ordinary secret store is not the vault. The architecture map describes it as
plaintext; the seam report could not inspect those files directly. The old invoice mandate tests are covered by
06-02/03 and exact-version approval tests owned by `Z3.3`; fixed-invoice-only wiring is retired by `Z9.8` after
§7.4 parity.

## Handoffs and parallel work

`Z1.4` consumes permit transaction; `Z3.3`/`Z3.4` own approval and grant deltas; `Z9.5` owns harness changes and
parity, `Z9.6` owns execute-only integration; `Z10.1` supplies route frame, `Z10.3` card presentation. `Z6.5`
can start after `Z2.2`; `Z9.9` adds the separate provider seam, `Z10.7` owns UI. `Z8.3` owns intersection proof.
Integrator resolves root/migration/wiring edits, never concurrent feature lanes.

`Z6.5b` proves masking at M5, while full 06-09 includes real backup artifacts and therefore belongs to `Z2.4` at
M7, with the complete deployment scan repeated at M8. `Z1.6` is the integration checkpoint for the
failure-streak portion of 06-07; it is not a new prerequisite for `Z6.2`.
`Z6.2a` proves permit opacity; `Z1.4a` owns the production actuator compile-failure proof. Zoom 2 owns schema;
zooms 4 and 6 supply decisions and values; only the integrator modifies the live dispatch transaction.
