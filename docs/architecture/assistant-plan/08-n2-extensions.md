# Plan 08: N2 extensions

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 8](../assistant-tech/08-n2-extensions.md). None of it is built: the owner postponed N2 on 2026-12-21.

## Scope and open decisions

Implements technical specification 08 §§1–9, 12, product §§2.2, 7.4–7.5, 8, ADRs 0017/0018. M9 packages can be
built and tested alongside M1–M8 but **built is not enabled**. No tool, source poll, owner test run or creation
page beyond draft runs on the owner's host until its deployed launcher and current-fingerprint probe pass. M8
explicitly proves this disabled state. Deploying M8 before M9 remains an owner decision.

The 2026-12-08 read-only prerequisite report found **no blocking gap**, not a passed S2 probe: Landlock
compiled-in status, runtime creation of an unprivileged user namespace, and delegated child-cgroup
creation/limits/freeze must be checked on the target host; bubblewrap 0.12.0 was present in the closure but not
executed. S2 remains pending, with host probe and latency thresholds plus owner-approved ADR before `Z8.2`
merges. Required isolation failures are fail-closed in production. Landlock is a second line: **if its absence
is permitted by spec §6.2**, report that absence rather than failing solely for it; do not treat that exception
as allowing failed required layers. Record the actual delegation layout in the fingerprint if adopted by a spec
amendment; provision distinct subordinate UID and GID ranges for the service user.

Three spec §10 contracts remain pending: coordinator-mediated read authorization, wait/resume for direct persona
N2 calls, and coordinated bundle backup/restore. Respective owners are spec author with zooms 6/9, 1/4/9, and
2/9. `Z8.10` cannot close its restore claim until that amendment; no implicit design decision here. S2's failure
changes the technical lead or latency design after specification review, not M1–M8. This chapter plans defensive
controls and synthetic allowed/denied fixtures only.

## Interfaces and ownership

Integrator fixes `ExtensionManifest`, canonical closed `Bundle` and SHA-256, newline JSON-RPC frames with 1 MiB
bound, `InvocationId`, sealed bundle FD and launch profile, attestation and lease messages; no secret or effect
key in payload frames. A single immutable `OperationDescription` and retained body bytes feed reviewer, card and
sender; broker owns latch, staging and final live guard. Launcher owns sandbox construction, teardown and lease;
engine creates pipes and performs attestation before `go`. `PollCommit` binds per-event outcomes, KV, cursor,
health and current version/grant/probe checks in one writer transaction. Integrator alone owns module roots,
migration numbers, Cargo/workspace lock, host wiring, generated files and cross-domain transaction registration;
launcher and broker lanes do not modify them.

## Ordered PRs

All packages are M9, including early implementations. Estimates count authored additions and deletions including
tests, excluding generated output. If any exceeds ~400, split it without changing package milestone or
prerequisites. Listed dependencies are §10 prerequisites, with explicit subunit order; in particular d/e precede
c for dispatch integration. Host-only results close G4, not the ordinary PR gate.

| PR / estimate / branch | Scope, interfaces, prerequisites and concrete done evidence |
| --- | --- |
| `Z8.1a` ~360 `feat/assistant-extension-bundle` | `crates/assistant-core/src/extension/`; depends `Z3.1`. Canonical closed bundle, paths, size, hash, manifest schema; `extension_bundle_rejects_invalid`, `extension_bundle_hash_on_spawn` pass using fake spawn. |
| `Z8.1b` ~350 `feat/assistant-extension-frames` | `crates/assistant-api/src/extension/`, follows `Z8.1a`; bounded versioned frames, manifest-only exports and deadline validation; `extension_manifest_exports_only`, `extension_minimum_deadline` pass. |
| `Z8.5` ~370 `feat/assistant-extension-sdk` | Python SDK and synthetic probe fixtures under extension test tree; depends `Z8.1`. Golden frame parity Rust/Python; allow/deny observations with no real credentials, no exploit directions; `sdk_golden_frames` passes. Host proof is `Z8.6` checkpoint. |
| `Z8.2a` ~390 `feat/assistant-launcher-auth` | `crates/assistant-launcher/src/` socket auth, sealed bundle/profile validation, identities; depends `S2`, `Z8.1`. `launcher_only_engine_identity` passes; actual S2 result is required, not assumed. |
| `Z8.2b` ~390 `feat/assistant-launcher-profile` | launcher profile, attestation and controlled service user after `Z8.2a`; `launcher_attestation_required`, `launcher_required_layer_fails_closed` pass against synthetic state; use real host for effective-profile proof. |
| `Z8.2c` 230–390 `feat/assistant-launcher-lease` | Launcher lease, freeze/thaw and teardown after `Z8.2b`; `launcher_lease_teardown_vm`, `launcher_freeze_thaw_vm` pass in `nix/vm/` using a disposable delegated service. |
| `Z8.3a` 220–370 `feat/assistant-extension-broker` | Engine `broker/authorization.rs`; depends `Z1.4`, `Z8.1`. Manifest/live grant intersection and latch; `broker_capability_live_revoke`, `broker_capability_denied`, `broker_caller_intersection`, `broker_latch_first_refusal` pass. |
| `Z8.3b` ~340 `feat/assistant-extension-kv` | engine `broker/kv/` after `Z8.3a`; caller partitions, staged writes, output schema; `broker_kv_staging`, `broker_output_schema` pass. |
| `Z8.3c` 210–380 `feat/assistant-extension-broker-limits` | Engine `broker/{limits,settlement}.rs` after `Z8.3a`; kill on disable, typed-call limits and doubt classification with a fake launcher. `broker_disable_kills_and_doubt` and broker limit boundaries pass; real limit proof is `Z8.9b`. |
| `Z8.4a` 200–360 `feat/assistant-extension-egress-policy` | Engine `egress/policy/`; depends `Z8.3`, `Z8.2`, `Z6.5`, `Z10.3`. Declared origins, no redirects, normalized resolution and pinned destinations; `egress_origin_rules`, `egress_redirect_not_followed`, `egress_checked_dns`, `egress_local_pin_and_protected_endpoints`. |
| `Z8.4b` 220–380 `feat/assistant-extension-review` | Engine `broker/review/decision.rs`, after `Z8.4a`; fixed decision matrix and immutable operation description, only approved text in goals. `review_matrix`, `review_card_send_same_digest`, `review_unrepresentable_escalates`, `review_goal_trusted_text_only`, `reviewer_down_no_card_no_streak`. |
| `Z8.4d` 180–320 `feat/assistant-extension-operation-envelope` | After `Z8.4a`, engine `egress/{operation,transport}.rs`: bounded response, authenticated TLS for credentials, declared operation + read/write classification and single-write budget. `egress_tls_secret`, `broker_read_and_single_write`, `broker_undeclared_operation`. Can run beside review policy on disjoint files once their shared description is fixed. |
| `Z8.4e` 220–390 `feat/assistant-extension-escalation` | After `Z8.4b`, `Z8.4d`, engine `broker/review/escalation.rs`: card/claim binding, freeze request through launcher port, digest/one-shot limits and final guard. `dispatch_revoke_after_card`, `dispatch_stale_generation_refused`, `approval_digest_once`, `escalation_one_and_fifth_refused`. The host proof lives in `Z8.9b`, not this PR. |
| `Z8.4c` 220–380 `feat/assistant-extension-effects` | Engine `egress/effects/`, after `Z8.4b`, `Z8.4e`; broker-only injection, idempotency and doubt; `effect_idempotency_key_broker_only`, `effect_doubt_by_class`, `extension_secret_echo_masked` with fake outside receiver and crash points. |
| `Z8.6` ~350 `feat/assistant-isolation-probe-gate` | engine `broker/probe/` and status; depends `Z8.2`, `Z8.5`. Current-fingerprint state, restart invalidation, owner notice; `probe_fingerprint_restart_gate` passes in CI; `target_host_probe_contracts` must pass on actual host before enabling. |
| `Z8.9a` 200–340 `feat/assistant-launcher-deployment` | `nix/modules/assistant-launcher.nix`, integrator registers flake/module; depends `Z9.11`, `Z8.2`. Dedicated user and subuid/subgid, cgroup delegation, pinned runtime/bubblewrap; `launcher_deployment_identity` in disposable Linux VM. |
| `Z8.9b` 240–390 `test/assistant-launcher-host-contracts` | `tests/release/assistant/isolation/`; after `Z8.9a`, `Z8.6`, `Z8.4`. Deploy launcher without enablement, run `target_host_probe_contracts`, then verify `host_identity_and_nondumpable`, `launcher_lease_teardown`, `launcher_loss_does_not_stop_engine`, `engine_death_tears_down_invocation_cgroup`, `kill_and_deadline_reap_entire_bounded_test_tree`, `pending_card_freeze_releases_worker`, `extension_limits_boundary_and_over`. This PR supplies host harness/scenarios; record the real result at M9 G4. |
| `Z8.7` ~360 `feat/assistant-extension-sources` | engine `broker/source/`; depends `Z7.8`, `Z8.4`. One atomic poll commit and live rechecks; `source_poll_atomic_outcomes`, `source_no_escalation` pass with crash barriers; required proofs: `source_poll_recheck_live_state`. |
| `Z8.8a` 230–370 `feat/assistant-extension-owner-tests` | Host `web/extensions/tests.rs` and engine test entry; depends `Z3.4`, `Z8.6`, `Z10.11`. `owner_only_extension_tests` against fixture broker; no test action on an unverified production host. |
| `Z8.8b` 180–340 `feat/assistant-extension-web-approval` | After `Z8.8a`, host `web/extensions/approval.rs` and release API fixtures: `extension_approval_web_only`, `all_card_kinds_bind_and_refuse_stale`, `web_only_cards_refuse_forged_telegram`. |
| `Z8.8c` 180–360 `feat/assistant-extension-creation-screen` | After `Z8.8b`, designer-owned `crates/assistant/web/src/screens/Extensions.tsx` and component tests: creation, owner test gesture and exact hash approval; disabled-state test refuses actions and explains why. Real sandbox starts still require `Z8.9b` host evidence. |
| `Z8.10` ~350 `feat/assistant-extension-upgrades` | engine `broker/upgrade/`, bundle backup adapter; depends `Z8.8`, `Z2.4`. `extension_upgrade_blocks_failures` passes; coordinated backup/restore is blocked until the cross-chapter spec is amended and a restore drill proves it. |

## Fakes and fixtures

`V.2` provides controlled clock, crash points, recording fake actuator and decision model; add fake launcher
with deterministic attestation and lease events, fake DNS/TLS and origin recorder, fake broker per test, bounded
frame fixtures, synthetic bundle versions and isolated KV. Add a `V.3`-based disposable Linux guest tier with a
delegated service for uid separation, lease teardown and freeze/thaw before the real deployment. CI policy
fixtures and guest tests never establish the owner's host fingerprint. Host-only tests verify effective
controls, namespace and cgroup creation, allowed operations, lease teardown and limits; absence of host evidence
leaves them pending. Never use live service credentials in verification fixtures.

## Contract coverage

Source: [zoom 8 §12](../assistant-tech/08-n2-extensions.md#12-checks). Tests are planned. The primary proof
closes the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 08-01 | An extension definition's hash covers its bundle; the engine refuses a spawn when the stored bundle's recomputed hash differs | `extension_bundle_hash_on_spawn` | engine integration | M9 | `Z8.1a` | — |
| 08-02 | The closed bundle format refuses symlinks, binaries, disallowed types, `..` paths, shadowing module names and oversize bundles | `extension_bundle_rejects_invalid` | unit | M9 | `Z8.1a` | — |
| 08-03 | Only manifest tools exist, with the approved descriptions and schemas | `extension_manifest_exports_only` | engine integration | M9 | `Z8.1b` | — |
| 08-04 | A host call outside the manifest's capabilities is refused with `capability_denied` | `broker_capability_denied` | engine integration | M9 | `Z8.3a` | — |
| 08-05 | A revoked or removed capability is refused at the next host call, mid-invocation | `broker_capability_live_revoke` | engine integration | M9 | `Z8.3a` | — |
| 08-06 | Disabling an extension kills its running invocations; a sent mutating request becomes a doubt by class | `broker_disable_kills_and_doubt` | engine integration | M9 | `Z8.3c` | — |
| 08-07 | A persona or workflow outside `allowed`, or not declaring the tool, cannot invoke it | `broker_caller_intersection` | engine integration | M9 | `Z8.3a` | — |
| 08-08 | The reviewer, the card and the sender use one description; the sent bytes match its digest | `review_card_send_same_digest` | engine integration | M9 | `Z8.4b` | — |
| 08-09 | A request not representable for review always escalates | `review_unrepresentable_escalates` | engine integration | M9 | `Z8.4b` | — |
| 08-10 | Redirects are never followed | `egress_redirect_not_followed` | engine integration | M9 | `Z8.4a` | — |
| 08-11 | Undeclared origins, schemes, userinfo, proxies and refused headers are refused | `egress_origin_rules` | engine integration | M9 | `Z8.4a` | — |
| 08-12 | A public origin resolving to a non-global address is refused after normalization; the connection uses the checked address | `egress_checked_dns` | engine integration | M9 | `Z8.4a` | — |
| 08-13 | A local origin is reached only at its pinned address and port; engine listeners and connector endpoints are refused even if declared | `egress_local_pin_and_protected_endpoints` | engine integration | M9 | `Z8.4a` | — |
| 08-14 | A credential-bearing request requires authenticated TLS | `egress_tls_secret` | engine integration | M9 | `Z8.4d` | — |
| 08-15 | A `read` tool or a source cannot send a mutating request; a non-read tool can send at most one | `broker_read_and_single_write` | engine integration | M9 | `Z8.4d` | — |
| 08-16 | A mutating request matching no declared operation is refused | `broker_undeclared_operation` | engine integration | M9 | `Z8.4d` | — |
| 08-17 | The pass/card table of section 4.4 holds row by row | `review_matrix` | engine integration | M9 | `Z8.4b` | — |
| 08-18 | The trusted review goal contains only hashed definition text; task titles appear only as quoted data | `review_goal_trusted_text_only` | engine integration | M9 | `Z8.4b` | — |
| 08-19 | The final guard check runs at send, after any card answer; a revocation during a pending card sends nothing | `dispatch_revoke_after_card` | engine integration | M9 | `Z8.4e` | — |
| 08-20 | A stale claim or lock generation at dispatch is refused | `dispatch_stale_generation_refused` | engine integration | M9 | `Z8.4e` | — |
| 08-21 | An approval applies to one digest, once | `approval_digest_once` | engine integration | M9 | `Z8.4e` | — |
| 08-22 | One escalation per invocation; a fifth simultaneous escalation is refused and the owner told | `escalation_one_and_fifth_refused` | engine integration | M9 | `Z8.4e` | — |
| 08-23 | A pending card freezes the invocation: no CPU, deadline paused, worker released | `pending_card_freeze_releases_worker` | owner host | M9 | `Z8.9b` | — |
| 08-24 | The first refusal latches: later host calls return `latched`, the outcome is the first refusal | `broker_latch_first_refusal` | engine integration | M9 | `Z8.3a` | — |
| 08-25 | Decision model down: `reviewer_unavailable`, no card, not counted in the failure streak | `reviewer_down_no_card_no_streak` | engine integration | M9 | `Z8.4b` | — |
| 08-26 | The broker sets the idempotency key only for declaring providers; the payload never sees it | `effect_idempotency_key_broker_only` | engine integration | M9 | `Z8.4c` | — |
| 08-27 | An `idempotent` doubt is re-called with the same key; a `non-idempotent` doubt becomes `unknown` | `effect_doubt_by_class` | engine integration | M9 | `Z8.4c` | — |
| 08-28 | No raw secret reaches the payload, a review prompt, a card or a log; responses echoing it are masked in raw, JSON, base64, percent and hex forms | `extension_secret_echo_masked` | engine integration | M9 | `Z8.4c` | — |
| 08-29 | Key-value spaces are partitioned by caller unless declared shared; writes are staged and committed with the outcome | `broker_kv_staging` | engine integration | M9 | `Z8.3b` | — |
| 08-30 | Each limit holds at its boundary and one unit over, and a breach fails only that step | `extension_limits_boundary_and_over` | owner host | M9 | `Z8.9b` | — |
| 08-31 | A manifest whose deadline cannot fit one review and one request is refused | `extension_minimum_deadline` | unit | M9 | `Z8.1b` | — |
| 08-32 | A tool output not matching its schema fails the step and is not checkpointed | `broker_output_schema` | engine integration | M9 | `Z8.3b` | — |
| 08-33 | A source poll commits events, key-value writes, cursor and *checked* together, or nothing; each event gets its outcome | `source_poll_atomic_outcomes` | engine integration | M9 | `Z8.7` | — |
| 08-34 | A poll is discarded if the source, extension version, grants or verification changed during it | `source_poll_recheck_live_state` | engine integration | M9 | `Z8.7` | — |
| 08-35 | A source never escalates; an inconsistent request reports *couldn't check* | `source_no_escalation` | engine integration | M9 | `Z8.7` | — |
| 08-36 | The payload's outside uid differs from the launcher's and the engine's; the launcher is non-dumpable | `host_identity_and_nondumpable` | owner host | M9 | `Z8.9b` | — |
| 08-37 | The engine sends `go` only when the attestation matches the expected profile | `launcher_attestation_required` | engine integration | M9 | `Z8.2b` | — |
| 08-38 | The launcher runs only a bundle hash and a profile from the engine's user, and never passes `--not-a-security-boundary` | `launcher_only_engine_identity` | engine integration | M9 | `Z8.2a` | — |
| 08-39 | A lapsed lease kills every invocation of that connection | `launcher_lease_teardown` | owner host | M9 | `Z8.9b` | — |
| 08-40 | Every contract of the probe (section 6.1) holds on the target host, and the allowed calls succeed | `target_host_probe_contracts` | owner host | M9 | `Z8.9b` | — |
| 08-41 | N2 stays disabled until a probe passes for the current fingerprint; a fingerprint change or a launcher restart triggers a new probe | `probe_fingerprint_restart_gate` | engine integration | M9 | `Z8.6` | — |
| 08-42 | A required isolation layer that cannot be applied stops the launch; no weaker fallback | `launcher_required_layer_fails_closed` | engine integration | M9 | `Z8.2b` | — |
| 08-43 | Tests start only from the owner's gesture, with the fake broker, no key-value space, no secret, no admission | `owner_only_extension_tests` | API | M9 | `Z8.8a` | — |
| 08-44 | Creation and update can only be approved in the web app | `extension_approval_web_only` | API | M9 | `Z8.8b` | — |
| 08-45 | A runtime or SDK upgrade re-runs every active extension's tests and blocks the failing ones | `extension_upgrade_blocks_failures` | engine integration | M9 | `Z8.10` | — |

## Reuse and retirement

Reuse the harness MCP supervision **pattern**, not its private process code: S3 found roughly 120 lines and
framing delegated to `rmcp`, so engine framing is new. Do not reuse stdio MCP as the N2 security boundary or
give N2 direct secrets. No invoice POC N2 implementation exists; no POC safety test is retired by this zoom.
`Z9.8` independently deletes fixed-invoice code only after §7.4 tests are carried or covered; replay fixtures
remain for `Z3.7`.

## Handoffs and parallel work

`Z3.1` supplies format foundations; `Z1.4` effect commits; `Z6.5` vault; `Z10.3` cards; `Z7.8` clock and `Z1.2`
per-event admission; `Z3.4` lifecycle and `Z10.11` surfaces; `Z2.4` backup and `Z9.11` deployment. Format/SDK
can run beside launcher after prerequisites; broker uses fake launcher while host work proceeds, with later
integration checkpoints for real launcher, freeze and egress. `Z9.11c` reports disabled status in M8 without
launcher, and `Z8.6` supplies current-fingerprint state in M9 only. Integrator coordinates roots, migrations,
cross-domain transactions and merged test evidence. CI evidence never substitutes for the S2 ADR, deployed host
probe or the three pending spec amendments.

Integration checkpoints: 08-01 needs the real spawn boundary in `Z8.2`; 08-06 needs sent-request effect handling
in `Z8.4`; 08-23 needs the actual `Z8.2` freezer and `Z8.4` card path; 08-30 needs launcher-enforced resource
limits and the step integration. These are evidence milestones for the tests owned above, not reverse merge
dependencies that would create a cycle. The direct-persona half of 08-20 remains pending its wait/resume
specification.
