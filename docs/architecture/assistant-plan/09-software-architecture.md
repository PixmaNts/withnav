# Software architecture: land the harness without changing WithNav

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 9](../assistant-tech/09-software-architecture.md) and [ARCHITECTURE.md](../../../ARCHITECTURE.md).

## Scope and open decisions

Implement [zoom 9 §§1–9 and 11](../assistant-tech/09-software-architecture.md), preserving the three
[owner decisions](../assistant-tech/09-software-architecture.md#10-owner-decisions): separate releases,
confined personas in the engine process, and vault keys confined to provider transport. See
[ADR 0017](../../adr/0017-assistant-generic-engine.md) and [ADR
0018](../../adr/0018-assistant-sqlite-storage.md).
Branches below start from the appropriate `develop` baseline or a required review slice. All
line ranges estimate authored additions and deletions, including focused tests. The milestone
integrator owns shared manifests, lockfiles, roots and `wiring.rs` unless a row assigns one of
those files to the integrator explicitly. Shared-code PRs run [WithNav
parity](00-general.md#72-g2-withnav-parity).

| Before | Open point and decision owner |
| --- | --- |
| Landing behaviour on `develop` | Pilot routes the proposed cut below for maintainer approval; inventory every upstream change before selecting what ships. A missing predecessor must not be imported silently. |
| Harness gate / persona service | The seam report (2026-12-08) confirms the main sites, not runtime results. Zooms 4 and 9 settle the watchdog setting and active-time/lock contract together, then pin them under a controlled clock. No new watchdog seam is presumed. |
| First provider key | Harness/provider maintainers review the new optional source and the construction/refresh call sites. No fallback to legacy key lookup on the assistant path. |
| New network-facing persona tool | Rights and egress policy for `web_fetch` needs a spec amendment; the tool stays out of the allow-list. |
| Deployment | N1 closure identity and N2 bundle backup are still specification decisions; neither an installed binary nor a read-only host inventory proves isolation. |

### Proposed cut of the existing line

`git rev-list --left-right --count develop...feat/assistant` on 2026-12-08 returned `0 188`
at `develop` `f34cdf6f` and `feat/assistant` `34c802e8`. The 188 include 34 merge commits. Do not
replay that range as one change. The line puts the harness extraction on top of WithNav changes,
so reconstruct the extraction on the baseline before accepting any behavioural delta. Inventory
non-merges, merge-only deltas, and patch-equivalent changes; attach the resulting ledger to the
first landing review. Assign reviewed changes to these scopes:

| Scope | Evidence on `feat/assistant` | Cut rule |
| --- | --- | --- |
| Behaviour-neutral library extraction | `d6b80601`, root facade, moved modules and host composition | Reconstruct from `develop` files, not the head's moved copies. Pin root public paths, tags, package contents and full event order. |
| Compaction | `b29bbda6`, `c01b0c10`, `de768722` | Summary continuation evidence and excerpt judging/budget are distinct from extraction; review their changed outcomes and split by behaviour. |
| Watchdogs, goal and limits | `414e3744`, `54d24e5d`, `7e39c84a`, `847f8386`, `3d45052b`, deadline fixes | Separate ledger/goal, model deadlines and watchdog decisions; review event ordering and stop-at-boundary cases per accepted slice. |
| Permissions and its clients | `c999acf5`, `0b8efc1f`, `ff793ee8`, `e67eee84` | Separate consequence rules, parallel review, and client projection; preserve causal dependencies on base permissions and memory controls. |
| Memory, projects, settings and diagnostics | `996570d3`, `6ada1d51`, `14967d58`, `ab22f904`, `f5efdf0d` | Separate persistence, proposal/command/API exposure, client projection, and layer records. Reconcile patch-equivalent memory commits with the ledger. |
| Assistant proof of concept and design | `30e8bbe4` onward, assistant-only code, assets and specs | Port the assistant on the approved harness cut. Keep authored behaviour slices separate from generated web assets. Do not intentionally enable real deployments. |

These are scope boundaries, not a cherry-pick recipe. The ledger must assign each retained change
to a buildable review slice and record deferred changes; update only the baseline expectations an
accepted behavioural PR intentionally changes. A buildable move that cannot be split after one
pass needs explicit maintainer size approval, not a disguised behaviour change.

The rename-aware comparison measured 742 paths, 113,562 added and 3,698 deleted lines, of which
43,528 added lines are under `crates/assistant/` (including built assets); about 41,000 are outside
assistant and documentation. This is inventory, not the approved scope. Do not project hundreds
of 400-line slices into M0's provisional 6–10 days: review an explicit large POC-only import,
separate mechanical moves, and accept or defer WithNav topics one by one. Re-estimate M0 after
the cut: baseline and scaffold still run as small independent work; landing has no defensible
elapsed estimate until the retained topics, exception approval and available reviewers are known.

## Interfaces and ownership

- **Crates.** `assistant-api` defines plain wire DTOs; `assistant-core` owns pure rules;
  `assistant-engine` owns state, SQL under `store/`, and the ports; `assistant` adapts them to the
  harness, web and network. `assistant-n1-worker` and `assistant-launcher` speak `assistant-api`
  frames only. The host does not depend on the WithNav root crate. Preserve `nav` release targets.
- **M1 ports.** In `assistant-engine/src/ports/`: `Actuator::perform(Permit, request)` takes a
  permit by value; `Models::{decide, complete}` returns a typed answer and usage; `Clock` provides
  `now` and a cancellable wait. The effect intent stays engine-owned; dropping a harness await may
  not cut commit 2. The engine test loader lives behind `test-support`, never a production route.
- **M2 session binding.** `PersonaSessions` delivers a briefing to `(TaskId, LockGeneration)`,
  reaches the current owner conversation and reports usage; `StepSessions` is added in M6 for
  claim-bound `llm` and `agent` sessions. Use a mandatory gate at the host constructor; the
  harness's `HostComposition` keeps `None` for WithNav. Gate input carries session and root
  identity, generation, gate point, tool, arguments and the actual resolved file targets. Only
  the trusted host constructs `OwnerText`; evidence from tools, children and machine bearer
  requests cannot do so. The engine rechecks grants and fencing in the dispatch transaction.
- **M5 provider key.** Add a host source keyed by resolved provider identity; pass an opaque,
  non-serializable credential to the transport's outgoing authentication only. Include initial
  load, resume, model switch, key rotation and cache reuse. `None` uses the existing `auth.json` /
  environment resolution unchanged; configured-source errors do not fall back.

## Ordered PRs

`Z9.1` and `Z9.2` start from `develop`. Test names below are planned; contract labels refer to
[zoom 9 §11](../assistant-tech/09-software-architecture.md#11-checks). Cross-zoom proofs in the table
below are written by the listed owner rather than duplicated. “Gate” means the named tests must run
on the merged revision, not just compile.

| Unit / milestone / branch / lines | Depends on | Scope, interface and result | Focused proof / done when |
| --- | --- | --- | --- |
| `Z9.1a` M0 `test/withnav-loop-baseline` 220–360 | None | Root `src/agent/` and `tests/fixtures/withnav-parity/loop/`: record normalized event order, permission decision and bus delivery under scripted models. | `withnav_loop_event_order_baseline`: compare full ordered records; normalize IDs and time without dropping events. |
| `Z9.1b` M0 `test/withnav-session-baseline` 250–390 | None | Root `tests/withnav_session_baseline.rs`, `tests/fixtures/withnav-parity/session/`: CLI/HTTP/SSE, persisted resume and permission answers. | `withnav_session_resume_wire_baseline`; reuse `tests/run_parity.rs`, `tests/server_sse.rs`, `tests/server_permissions.rs`, `tests/session_replay.rs`. |
| `Z9.1c` M0 `test/withnav-provider-release-baseline` 200–360 | None | `tests/withnav_provider_baseline.rs`, `tests/fixtures/withnav-parity/{provider,release}/`: assignment and auth-header captures, target package inventory; record TUI and extension suite outputs via their existing tests. | `withnav_provider_auth_baseline`, `withnav_release_inventory_baseline` on Linux, Windows and VSIX; fake-auth fixtures only. |
| `Z9.2a` M0 `docs/assistant-landing-cut` 180–350 | `Z9.1` | `docs/architecture/assistant-landing.md`: ledger for the reviewed cut above, with dependency, parity attestation and review size per retained slice. | Compare against non-merge and merge diff inventory; no unassigned retained delta; maintainer approval recorded before accepting changed behaviour. |
| `Z9.2b` M0 `refactor/withnav-harness-extraction` 300–400 per review slice | `Z9.2a` | Root `src/lib.rs`, exact module moves, compatible re-exports, harness manifest/integration via integrator; split independent exact relocations from composition/API adaptation where each intermediate tree builds. | `withnav_move_preserves_baseline` with unchanged CLI/HTTP/SSE, permission/bus, captures and release lists. Pure movement is classified separately using rename-aware diff; large inseparable wiring needs explicit size exception. |
| `Z9.2c` M0 `feat/withnav-<accepted-topic>` 200–400 each | `Z9.2b`; prerequisites in accepted ledger | One reviewed topic at a time in its implementing module, tests and changelog; no assistant feature mixed in. The branch template expands to the final concrete PR list in the ledger. | Full parity for unrelated recordings; explicit before/after fixture for each planned change. |
| `Z9.2d` M0 `feat/assistant-host-foundation` explicit size exception | `Z9.2b`; only approved topics actually needed | One assistant-only POC import, with an authored/generated inventory, no `nav` dependency, and manifest registration by integrator; maintainer must approve the exception before landing. | `a_directory_overlapping_withnavs_is_refused`, assistant POC checks, `nav_release_excludes_assistant`. |
| `Z9.3a` M0 `feat/assistant-workspace-boundaries` 220–390 | `Z9.2` | Integrator-only: root `Cargo.toml`, five small crate manifests and entry points, target stubs; `scripts/ci/check-assistant-boundaries.*` checks normal/build/dev edges and workspace member closure. | A1–A3/C1–C3/W1: deliberately forbidden edge fails; Linux and actual Windows CI succeed; required proofs: `assistant_dependencies_cover_every_member`, `assistant_dependencies_no_nav_root`, `assistant_dependencies_no_reverse_edge`, `assistant_engine_excludes_harness_and_axum`, `assistant_pure_crates_exclude_io_dependencies`, `assistant_worker_and_launcher_dependencies_are_narrow`, `rust-windows`. |
| `Z9.3b` M0 `test/assistant-build-parity` 180–330 | `Z9.3a` | Integrator-only: `scripts/ci/check-withnav-features.*`, `crates/assistant-engine/clippy.toml`, `.github/workflows/ci.yml`; compare resolved shared features alone/in workspace, pin SQL privacy, add assistant web `typecheck` and `test`. | B1/D1: locally introduced feature drift and SQL leak fail; unchanged workspace, independent `nav` and Windows jobs pass; required proofs: `engine_sql_types_are_private_to_store`, `withnav_resolved_features_match_standalone`. |
| `Z9.4a` M1 `feat/assistant-headless-effect-ports` 180–320 | `Z9.3` | Engine `ports/{actuator,clock}.rs`, test support entry; declare engine-facing value types with zooms 1/6 and consume the guard-created permit when dispatch is wired. | `headless_actuator_uses_owned_permit`, `headless_clock_controls_wait`; release has no loader or test symbols. |
| `Z9.4b` M1 `feat/assistant-headless-model-port` 180–320 | `Z9.4a` | Engine `ports/models.rs`, `test_support/definition_loader.rs`; result/usage shapes and explicit test install only; normal start has no definitions active. | `headless_model_port_returns_reported_usage`, `release_cannot_install_unapproved_definition` (release CLI/API plus compile boundary). |
| `Z9.5a` M2 `feat/harness-model-tool-gate` 250–390 | `Z9.2`, `S3` readiness in zoom 11 | Harness `agent/{host,loop}.rs`, `agent/tool_gate.rs`, tests and mechanically affected composition literals only. Add optional policy, gate dispatch immediately before dispatch and validated skill before append. | `gate_counts_one_dispatch_per_registry_call`, `permission_denial_does_not_reach_tool_gate`; count skill separately because it does not dispatch. `None` preserves order. |
| `Z9.5b` M2 `feat/harness-gate-interaction-boundaries` 240–390 | `Z9.5a` | Same seam review stack; gate distinct `ask` and permission yields; `request_secret` already disabled and has no yield. Gate allowed resumes before branch actions, including the distinct skill resolver; recheck on dispatch as appropriate. Host/runtime commands are not model dispatch and stay outside this seam. | `gate_refuses_at_all_action_boundaries`, `resume_checks_gate_for_bypass_review_and_captain`, `gate_none_matches_withnav_event_baseline`; gated errors leave no pending question, appended skill, started child, or effect. Do not ship the assistant policy on the partial seam. |
| `Z9.6a` M2 `feat/assistant-persona-service-versions` 240–380 | `Z9.5`, `Z6.3`, `Z3.6`, `Z4.4`, `Z1.8` | Host `personas/{service,hooks}.rs`: version-pinned service and registration before dispatch; fresh and resumed hooks reinstall engine tools; subagent inherits root identity and ceiling; HTTP-only `ToolScope` without credentials. | `retired_persona_service_finishes_existing_sessions`, `resumed_persona_reinstalls_engine_tools_and_gate`, `derived_child_cannot_widen_tool_ceiling`, `all_persona_compositions_require_gate`, `persona_resume_rejects_yolo_and_bypass`. |
| `Z9.6b` M2 `feat/assistant-persona-task-sessions` 240–390 | `Z9.6a`; approved active-time/watchdog amendment | Host `personas/{tasks,workflow_tool}.rs` over engine call/lock ports. A native call awaits a durable run without occupying an engine worker. Prefer the assistant's existing watchdog setting sized for quiet-hours waits; the amendment chooses and pins the setting. Engine active-time limits and lock loss still apply. | `persona_sync_call_survives_fifty_minute_card_without_false_stall`, `persona_sync_request_rejoins_after_session_death`, `stopping_persona_leaves_effect_commit_two_running`. Pair with a hanging active call; expiry and stop stay effective. |
| `Z9.6c` M2 `feat/assistant-persona-owner-and-model-adapters` 220–360 | `Z9.6a` | Host `personas/{owner_text,model_tools}.rs`, `models.rs`; owner provenance constructor and token-reporting decision adapter over `SystemOneClient::decide`. Scripted/local no-valuable-key models only; usage/price enforcement comes in M3. | `decision_adapter_preserves_reported_tokens`, `machine_input_cannot_create_owner_text`. M4 adds browser/Telegram identity test on real routes. |
| `Z9.6d` M2 `test/assistant-task-session-boundaries` 180–340 | `Z9.6b`; engine task operations already merged via `Z4.4` | Host `tests/persona_task_boundaries.rs`; run real harness through fenced expiry, finish, concurrency and live-output rights; no engine or harness edits. | `expired_task_fence_refuses_write_and_effect`, `missing_finish_reminds_once_then_blocks`, `dispatch_limits_reserve_incident_slot`, `execute_only_outputs_not_inputs`, `persona_permission_yield_is_tool_error_without_card`. |
| `Z9.7a` M3 `feat/assistant-engine-host-wiring` 240–390 | `Z7.3`, `Z7.5`, `Z10.2` | Integrator-only `crates/assistant/src/{wiring,main}.rs` and `cli/`: start engine first then adapters, reverse order on shutdown; `serve` flips once, no `work.db` migration or dual start. | `serve_starts_only_engine_after_switch`; run mail to kanban with test-only workflows; the release build cannot activate a definition via a fixture. |
| `Z9.8a` M4 `test/assistant-retirement-safety-ledger` 160–320 | `Z3.3`, `Z10.3`, `Z10.5` | Materialize the disposition inventory below from the POC commit and attach executed replacement results. Move fixtures only if not already carried by their feature; feature PRs own replacement tests, not this audit PR. | `poc_safety_cases_preserved`: [§7.4](00-general.md#74-what-parity-with-the-proof-of-concept-means) proofs all pass before deletion. Full draft evolution waits for M6. |
| `Z9.8b` M4 `refactor/assistant-retire-invoice-runtime` 220–400 per coherent deletion | `Z9.8a` | Host retired `workflow/`, `store.rs`, `domain.rs`, `routine.rs`, `facts.rs`, `host.rs`; delete obsolete APIs/fixtures only after their replacement or disposition. Sequence by connected dead entry point, never delete active adapters. | `serve_never_opens_poc_work_db`; unchanged release-build invoice/receipt and ambiguous-send VM scenarios. Retain fixture history even if code dies. |
| `Z9.9a` M5 `feat/harness-provider-credential-source` 260–400 | `S3`, `Z6.5`, `Z9.2` | Shared-only seam: `withnav-harness/src/session/{service.rs,service/resolve.rs}`, provider auth/client only where needed, shared tests and composition call sites. Intercept resolved provider key source without replacing the legacy path. | `withnav_legacy_auth_is_unchanged_without_source`, `configured_source_key_reaches_only_provider_header`, `configured_source_error_never_falls_back`; include assignment change and resume. |
| `Z9.9b` M5 `feat/assistant-vault-provider-adapter` 200–340 | `Z9.9a` | Host `personas/provider_credentials.rs` and integrator wiring, wired to vault name and owner scope. All supported real model adapters use only this trusted-key path; report unavailable if vault locked. | `vault_provider_key_only_in_transport_header`; canary absent from debug/log/context/history/stream/backup artifacts; first successful real model while no raw value appears in artifacts. |
| `Z9.10a` M6 `feat/assistant-llm-step-sessions` 230–390 | `Z9.6` | Host `personas/steps/llm.rs`, engine `ports/step_sessions.rs`, step history handle. Fixed prompt/declared tools, workflow grants under claim generation; no persona memory, contract or skills. | `llm_step_session_uses_only_declared_tools_and_workflow_rights`. |
| `Z9.10b` M6 `feat/assistant-agent-step-sessions` 210–360 | `Z9.10a` | Host `personas/steps/{agent,history}.rs`; persona contract and skills but workflow rights and declared tool ceiling; separate step history keyed by run, available to purge. | `agent_step_session_uses_only_declared_tools_and_workflow_rights`, `step_history_is_not_persona_history`; kill mid-stream leaves no partial durable assistant message. |
| `Z9.10c` M6 `test/assistant-step-artifact-boundaries` 130–270 | `Z9.10b`, M5 synthetic secret gate | Host `tests/step_artifact_boundaries.rs`: extend M2 composition fixtures and M5 canary to both real step services. | `persona_and_step_tool_ceiling_and_http_mcp_are_pinned`, `vault_canary_absent_from_session_and_step_artifacts`. |
| `Z9.11a` M7 `feat/assistant-nixos-service` 220–380 | `Z2.4` | `nix/modules/assistant.nix`, integrator flake and `nix/packages.nix`: pin separate package/service user, directory permissions, `LoadCredentialEncrypted`, TLS/origin configuration per host settings; no launcher enabled. | `assistant_nixos_starts_with_separate_identity`, `assistant_nixos_missing_credential_reports_pause` in VM. |
| `Z9.11b` M7 `feat/assistant-nixos-backups` 180–320 | `Z9.11a` | `nix/modules/assistant-backup.nix`, `tests/vm/assistant-backup.nix`: integrate maintenance consistent copy with backup directory, timer and restore runbook. | `assistant_nixos_backup_restore_resends_nothing`; restore and inspect copy without delivering a real outside effect. Deployment/observation is M8, launcher provisioning is `Z8.9`. |
| `Z9.11c` M7 `feat/assistant-n2-disabled-status` 80–180 | `Z9.11a` | Host `web/settings/isolation_status.rs` and host startup configuration: report N2 unverified/unavailable when the launcher path does not exist; refuse execution or expose no execution entry point. No launcher/client or probe dependency in the M8 build. | `assistant_without_launcher_reports_n2_disabled`; build and test without launcher, then `V.6a` repeats on the deployed artifact. `Z8.6` later replaces the fixed status with fingerprint proof. |

Treat the two gate slices as one shared change for parity and exposure. If both cannot be staged
as separately reviewed PRs with no partially installed seam on `develop`, use one atomic landing
after staged review and record the size exception. Provider host wiring is not part of the
shared-only provider PR. Files named for future modules are ownership/composition targets, not
claims that those paths already exist.

## Fakes and fixtures

- Baseline scripted paths: `tests/phase1_wire_golden.rs`, `tests/provider_request_capture.rs`,
  `tests/run_parity.rs`, `tests/server_sse.rs`, `tests/server_history_snapshot.rs`,
  `tests/server_permissions.rs`, `tests/subagent_delivery.rs`, TUI snapshots in
  `crates/withnav-tui/tests/` and the extension's compile/test job. On today's `develop` the
  equivalent loop, permission and bus tests live in the root crate. `tests/host_composition.rs`
  begins with the harness extraction; it is not pre-move baseline evidence.
- Extend the harness's `agent/loop_permission_tests.rs` and `session/test_points.rs` patterns for
  a denying, counting or timing-out gate; use fake provider HTTP to capture auth and stream a
  stopped turn. Gate refusal tests count forbidden effects as well as error messages.
- Use the engine kit's recording actuator, manual clock and card answer adapter. Queue another
  independent task during a held native call, then answer after 50 minutes in simulated time.
  Test a longer quiet-hours wait separately. Against the baseline watchdog setting, verify the
  stale native wait enters review; with the approved host setting it must not. A watchdog Stop
  settles at the tool boundary, not by killing the engine-owned work.

## Contract coverage

Source: [zoom 9 §11](../assistant-tech/09-software-architecture.md#11-checks). Tests are planned. The primary
proof closes the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| A1 | No non-assistant member depends on an assistant crate, in normal, build or dev edges | `assistant_dependencies_no_reverse_edge` | build | M0 | `Z9.3a` | — |
| A2 | No assistant crate depends on the `withnav` root | `assistant_dependencies_no_nav_root` | build | M0 | `Z9.3a` | — |
| A3 | The member list in A1 is complete | `assistant_dependencies_cover_every_member` | build | M0 | `Z9.3a` | — |
| A4 | Today's directory rule still holds | `a_directory_overlapping_withnavs_is_refused` | unit | M0 | `Z9.2d` | — |
| B1 | Adding the assistant crates does not change the features WithNav's shared dependencies are built with | `withnav_resolved_features_match_standalone` | build | M0 | `Z9.3b` | — |
| C1 | The engine never compiles the harness | `assistant_engine_excludes_harness_and_axum` | build | M0 | `Z9.3a` | — |
| C2 | `assistant-api` is data only; `assistant-core` does no I/O | `assistant_pure_crates_exclude_io_dependencies` | build | M0 | `Z9.3a` | — |
| C3 | The worker and the launcher carry the smallest dependency set | `assistant_worker_and_launcher_dependencies_are_narrow` | build | M0 | `Z9.3a` | — |
| D1 | `rusqlite` types are private to `store/` | `engine_sql_types_are_private_to_store` | build | M0 | `Z9.3b` | — |
| E1 | A permit cannot be built outside the guard, copied or reused | `permit_constructor_clone_and_reuse_do_not_compile` | build | M1 | `Z6.2a` | — |
| E2 | Effectful client methods need the actuator module or a permit | `telegram_poller_cannot_call_send_without_permit` | build | M4 | `Z10.4b` | — |
| F1 | The gate is consulted at dispatch exactly once per call that runs | `gate_counts_one_dispatch_per_registry_call` | host integration | M2 | `Z9.5a` | (and skill load separately) |
| F2 | A refusal at each point leaves no trace but the tool error | `gate_refuses_at_all_action_boundaries` | host integration | M2 | `Z9.5b` | — |
| F3 | The gate fails closed | `tool_gate_refuses_error_timeout_and_unknown_session` | host integration | M2 | `Z6.3b` | — |
| F4 | The gate only narrows | `permission_denial_does_not_reach_tool_gate` | host integration | M2 | `Z9.5a` | — |
| F5 | No persona or step composition is built without a gate | `all_persona_compositions_require_gate` | host integration | M2 | `Z9.6a` | extend to step kinds with F8 in M6 |
| F6 | Persona sessions never run in yolo or bypass | `persona_resume_rejects_yolo_and_bypass` | host integration | M2 | `Z9.6a` | — |
| F7 | A revocation reaches a running session's next call | `revocation_blocks_next_call_in_same_turn` | host integration | M2 | `Z6.3b` | — |
| F8 | An `agent` or `llm` step session holds only its declared tools, with the workflow's rights | `agent_step_session_uses_only_declared_tools_and_workflow_rights` | host integration | M6 | `Z9.10b` | `llm_step_session_uses_only_declared_tools_and_workflow_rights`; fixed-prompt proof in `Z9.10a` |
| F9 | Gate `None` leaves WithNav unchanged | `gate_none_matches_withnav_event_baseline` | parity | M2 | `Z9.5b` | — |
| G1 | File tools reach only the persona folder | `persona_file_tools_refuse_resolved_targets_outside_root` | host integration | M2 | `Z6.3a` | — |
| G2 | A read a permission flow allows outside the folder is still refused | `persona_gate_narrows_permission_flow_allow` | host integration | M2 | `Z6.3a` | — |
| G3 | A harness permission question becomes a tool error, never a card | `persona_permission_yield_is_tool_error_without_card` | host integration | M2 | `Z9.6d` | — |
| H1 | No vault value enters a transcript, tool, event or log | `vault_canary_absent_from_session_and_step_artifacts` | host integration | M6 | `Z9.10c` | persona canary M5 `V.4d` |
| H2 | A provider key appears only in trusted transport's outgoing authentication header | `vault_provider_key_only_in_transport_header` | host integration / VM | M5 | `Z9.9b` | — |
| H3 | The tool ceiling matches the allow-list of 5.4 | `persona_and_step_tool_ceiling_and_http_mcp_are_pinned` | host integration | M6 | `Z9.10c` | persona subset M2 `Z6.3b` |
| I1 | Only an authenticated owner action produces `OwnerText` | `owner_text_requires_paired_csrf_or_verified_telegram_owner` | API | M4 | `Z10.5a` | — |
| J1 | A killed N1 worker or an unavailable launcher does not stop the engine | `launcher_loss_does_not_stop_engine` | owner host | M9 | `Z8.9b` | (M5 worker prerequisite: `n1_worker_crash_isolated`) |
| J2 | No sandbox outlives the engine | `engine_death_tears_down_invocation_cgroup` | owner host | M9 | `Z8.9b` | — |
| J3 | An explicit kill and a passed deadline end the sandbox's whole process tree | `kill_and_deadline_reap_entire_bounded_test_tree` | owner host | M9 | `Z8.9b` | — |
| J4 | Before the probe passes, only Monty workers start; the CPython fallback refuses to start without the launcher | `preprobe_pool_starts_monty_only` | engine integration | M5 | `Z5.2b` | — |
| K1 | Stopping a turn never cuts commit 2 | `stopping_persona_leaves_effect_commit_two_running` | host integration | M2 | `Z9.6b` | — |
| K2 | A synchronous call stays open through a card without blocking other sessions or exhausting the active duration | `persona_sync_call_survives_fifty_minute_card_without_false_stall` | host integration | M2 | `Z9.6b` | — |
| K3 | A synchronous call survives the session dying, and a retry with the same request id returns the same run | `persona_sync_request_rejoins_after_session_death` | host integration | M2 | `Z9.6b` | — |
| K4 | A persona version change starts new sessions on the new service and lets old ones finish | `retired_persona_service_finishes_existing_sessions` | host integration | M2 | `Z9.6a` | real activation repeated M6 |
| W1 | The workspace still builds and tests on Windows | `rust-windows` | build | M0 | `Z9.3a` | — |
| W2 | Release builds carry no test seam | `release_cannot_install_unapproved_definition` | build | M1 | `Z9.4b` | release and `test-support` release checks |
| W3 | Generated TypeScript and OpenAPI match `assistant-api` | `generated_assistant_wire_matches_source` | build | M3 | `Z7.4` | — |
| W4 | Jev usage is recorded per call; harness-internal decision calls are counted per persona | `decision_usage_is_reported_and_internal_calls_counted_not_billed` | host integration | M3 | `Z4.5a` | — |

## Reuse and retirement

- Reuse `crates/withnav-harness/src/{session/service.rs,session/hooks.rs,session/store.rs,agent/loop.rs}`
  and the bus's next-turn delivery, skill discovery, permissions, provider clients and redaction;
  only the tool gate and credential-source seams change shared behaviour, on an opt-in path.
  `Registry::dispatch` awaits native tools directly (`tools/mod.rs:360–383` on the planning base);
  MCP's timeout is per MCP call, not a native workflow deadline. Still exercise the whole persona
  call with the real harness. Resume has bypass, Metacognition and Captain branches plus the
  special skill path; `ask` and permission yield separately. No `request_secret` yield exists.
- Reuse the history store's **per-turn snapshot** guarantee for durable conversation history,
  not for live SSE or arbitrary persisted events. Kill a streamed turn and verify no partial
  assistant message in the recovered transcript; projection and startup repair are zoom 10's.
- Adapt `crates/assistant/src/{persona_host,persona_mcp,profile,personas,ask,decision_flows,dirs}.rs`.
  Reuse version-specific composition, scoped MCP and the durable interruption pattern. Remove
  machine bearer owner impersonation and POC harness permission questions. Carry persona scope,
  restart and no-rerun cases from `src/ask/tests.rs`, `tests/bootstrap.rs` and `tests/api.rs`; mark
  POC routes/tool names and invoice-specific prompt assertions obsolete only after checking the
  product path still has a proof.
- Follow the supervision pattern in `crates/withnav-harness/src/mcp/connection.rs:177–300`:
  private implementation about 120 lines (December 8 report), process grouping, cleared environment,
  bounded teardown and redacted diagnostics. Do not extract it. `rmcp` supplies framing there;
  assistant bounded frames are new and belong to zooms 5/8.

### Proof-of-concept retirement ledger

Inventory on the planning base: **232 Rust test declarations** (173 under `src/`, 59 under
`tests/`), plus **46 web cases**. Counts below cover all declarations, not successful executions.
Paths are relative to `crates/assistant/`. For mixed rows the case rule is the disposition: keep
or replace the named product properties and retire the remaining obsolete mechanics. A new
feature proof is written by its owner; the M4 audit attaches actual results to every retained
case. For a property deliberately absent until M6/M7, retain its synthetic input or old test
record, name its future owner, and do not mark that future proof passed at M4.

| Source and count | Disposition and receiving PRs |
| --- | --- |
| `src/ask/tests.rs` (25) | Carry owner routing and durable conversation/interruption (`Z10.5a/b`), scope and skill refusal (`Z9.6a`, `Z6.3a/b`), started/unstarted and effect-aware restart (`Z4.3b`, `Z4.4b`, `Z9.6d`). Retire one-pass CLI settlement, sentinel-line approvals, the old shopper-only path and harness permission cards; those are not product authorization. |
| `src/{assets,auth,dirs,pairing}.rs` (11), `tests/pairing.rs` (7) | Carry directory and alias fixtures (`Z9.2d`), assets/API separation, authentication and one-use pairing (`Z10.1a/b`). Replace old owner-cookie/bearer differences with the specified route-class, CSRF and origin checks; cover task, suggestion and decision views (`Z10.2a`, `Z10.3a`, `Z10.8a`). |
| `src/{decision_flows,facts,host,mailbox}.rs` (5) | Carry bounded decision/usage and trusted provenance (`Z9.6c`, `Z1.9`, `Z10.5a`), retain mailbox fixture and failed-read case (`Z7.2a/b`). Retire the facts store and local-file cursor implementation. |
| `src/gateway/telegram/tests.rs` (15) | Carry owner/group/topic and offset/durable inbox, single worker and safe discovery (`Z10.4a`); rate, ambiguity, splitting, final answer and dead routes (`Z10.4b–e`, `Z10.3a/b`). Retain reminder/digest fixtures for M7 (`Z4.7`, `Z10.13b`); retire payment-specific transitions. |
| `src/{persona_host,persona_mcp,personas,profile}.rs` (10), `tests/bootstrap.rs` (7) | Carry per-persona composition, child/refresh scope and owner provenance (`Z9.6a/c`, `Z6.3b`), isolated directory and startup (`Z9.2d`, `Z9.7a`). Replace the tool-less POC host profile and fixed shopping/extraction roles with the corresponding declared tool allowances. |
| `src/{routine,settings}.rs` (5), `tests/digest.rs` (5) | Carry time arithmetic (`Z7.7`), seed/validation (`Z10.6a/b`) and source-failure visibility (`Z7.2b`). Preserve digest data, catch-up and idempotency fixtures for `Z7.8`/`Z10.13a/b`; retire legacy digest-to-activity migration and fixed mail model output. |
| `src/workflow/{api,authoring,bridge}.rs` (16), `src/workflow/edit/tests.rs` (4), `src/workflow/setup.rs` (2) | Carry owner-only exact import/approval, stale/invalid refusal and grant checks (`Z3.1a/b`, `Z3.2a/b`, `Z3.3a/b`, `Z10.3a`); reuse decision locality/failure fixtures in `Z7.3`. Keep edit replay evidence for `Z3.4`, `Z3.7` and `Z10.11`; retire the fixed step list, old project-file/edit endpoints, old payment/undo and replay of the superseded approval protocol. |
| `src/workflow/extraction.rs` (17) | Carry no reverse model selection, tool-less/timeout/safe bounded output, transport failure and malformed-response cases as applicable to `Z7.3` and `Z1.9`, after the mail schema amendment. Retain invoice date/receipt fixtures for `V.4b`; retire old pinned extraction adapter and transport-specific conventions not in the new spec. |
| `src/workflow/tests.rs` (63) | Replace invoice/receipt and ambiguous selection with `V.4b/c` plus `Z4.2` revision/race tests; authority/fencing with `Z1.4a–c` and `Z3.3a/b`; durable state, duplicates, pinned versions and unknown effects with `Z1.2a/b`, `Z1.3`, `Z1.4b/c`; outages and invalid extraction with `Z1.9`/`Z7.3`. Retain civil-date/reminder/amount fixtures where supported in the new model; retire assertions about payment undo, TOML companions, legacy unchecked-state repair and fixed invoice continuations. |
| `tests/api.rs` (13) | Carry auth/route/static separation (`Z10.1`), engine API provenance/history (`Z10.2b`), SSE replay (`Z7.5`), exact approval (`Z10.3a`) and Telegram destination/health (`Z10.4e`); replace projections of POC records and old schema fallbacks. |
| `tests/domain.rs` (11), `tests/invoice_journey.rs` (5) | Carry atomic answers, schema constraints and durable history (`Z1.8a`, `Z2.2`, `Z10.2b`) and end-to-end accepted-but-unacknowledged send (`Z10.4b`, `V.4c`). Preserve mail/receipt, reminder/TTL and ambiguity fixtures for `V.4b/c/g`, `Z4.7`; retire `work.db` migrations and payment undo mechanics. |
| `tests/mail_gateway.rs` (7), `tests/seed.rs` (4) | Carry fail-closed discovery, reconciliation and mail listing/restart (`Z7.2a–c`, `V.4b`). Keep synthetic seed data and isolated temporary fixtures with `V.2`; retire seed/display data from release, old CLI and fixed-reader wiring. |
| `web/src/api/{events,http,mock/server}.test.ts` (35) | Carry generated transport/auth, reconnect and projection (`Z10.1b`, `Z10.8a/c`), one-shot approval and provenance (`Z10.10`), and recent history/source truth (`Z10.8b`). Reuse draft, rights and receipt fixtures (`Z10.11`, `V.4e`); retire old payment undo, old endpoints and mock-only behaviour not in the spec. |
| `web/src/{components/DecisionCard,lib/format,lib/router,screens/Team}.test.*` (11) | Carry answer/withdrawn provenance (`Z10.10a`), formatting and navigation for retained screens (`Z10.8a/b`), source/destination health (`Z10.4e`, `Z10.11c`); retire authorization undo and routes removed by the new screen map. |

## Handoffs and parallel work

- Before M0 landing: `Z9.1a–c` work on disjoint test and fixture files; `V.1`, host prerequisites
  and the VM spike do not touch them. `V.5` consumes the recordings. `Z9.3` follows the approved
  landing cut; no other lane edits the workspace manifest.
- After `Z9.3`, `Z9.4` fixes engine port shapes for `Z1.3`/`V.2`; it can run alongside pure rules,
  input envelope and storage, with one integrator for type registrations and permit dependencies.
- `Z9.5` is independent of the M1 engine; the host does not ship until `Z6.3`, `Z3.6`, `Z4.4` and
  `Z1.8` wire live rights, persona definitions, task locks and waits. The engine and harness
  lanes write separate crates; only the shared seam lane edits the harness.
- `Z9.6` supplies scripted persona/model adapters to `Z7.3` and `Z4.5`, later `Z9.10` and the
  coordinator. M3 wiring also waits for read-route bodies (integrator); M4 legacy deletion waits
  for the entire safety ledger, not just the absence of old route references.
- M5 shared credentials and the N1 pool can proceed on separate worktrees; host vault activation
  is sequential with the vault and credential seam. `Z9.10` hands step retention to `Z2.3` and
  session execution to `Z1.11`; `Z9.11` hands packaging to `V.6` and a base service to `Z8.9`.
