# Verification: close milestones on observed results

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: the tests beside the code, `crates/assistant/tests/` and `.github/workflows/ci.yml`.

## Scope and open decisions

This plan owns shared evidence, not the features. Use [general plan §§6–8](00-general.md#6-test-strategy)
and the ten chapter Checks tables for the evidence required at each milestone. All tests and
scenarios below are **planned**, except for the dated investigation results in the next table. The
milestone integrator validates the combined result; one PR author owns each focused test.

| Investigation (2026-12-08) | Result and consequence |
| --- | --- |
| `S1` | Trial PASS: 30/30 N0 conditions and 15/15 N1 transforms, no false accept observed in the exercised cases. Keep the checked Python subset and Monty 1.7.0. The throwaway checker used CPython AST; there is no measured Rust parser/evaluator effort, Monty parser/type-checker result, owner-written-case result or target-host runtime proof. CEL was written, not executed. Archive the synthetic inputs, pinned oracle and manifests before the runtime ADR. The engine must enforce the 1 MB serialized output cap before buffering; the production cap has not been tested. |
| `S2` | No blocking prerequisite found on pixma-nas. Not a sandbox or latency PASS. The target-host probe must still observe runtime user namespaces, Landlock compiled-in/ABI status, and delegated child-cgroup creation and limits (including freeze/thaw), plus real launcher startup. Keep N2 off until the appropriate probe passes for the current fingerprint; [zoom 8](08-n2-extensions.md) owns the probe and documents Landlock's reporting rule. |
| `S3` | Read-only partial confirmation: actual `ask` and permission yields, no `request_secret` yield, three permission-resume branches, a separate skill resolver, and a **new** credential source. A native call pending without progress enters watchdog review with today's default; stopping happens at a boundary. The durable transcript is a per-turn snapshot, not a guarantee about live deltas. MCP supervision is a private ~120-line pattern; `rmcp` supplies its framing. [Zoom 9](09-software-architecture.md) owns the executable seam and parity proofs. |
| `S4` — VM rig | No report supplied. Prove KVM, Thunderbird extension reconnect, fixture mail, observed power cut and wall-clock jump, and pairing three times with scripted assertions. VM owner records what passed. If automation cannot drive the desktop, record a manual run separately; it does not pass the computer-use gate. |
| `S5` — mail send | No report supplied. Follow [general plan §8.1](00-general.md#81-spikes). Without a verified negative, a missing copy is not evidence of “not sent”: no automatic retry of an unknown outcome. Mail owner resolves whether verification is supported. |

The reports of these investigations are not kept in the repository. They were dated evidence, not PR
prerequisites that silently replace the specification. Before production, the pilot routes the general plan's M8/M9 deployment-order
decision; this plan retains M8 without N2 and M9 for enabling it. The real host and credential
checks cannot be closed by the VM owner.

## Interfaces and ownership

- **Contract result:** `zoom`, `Checks` row, proof identifier, layer, owner unit, first complete
  milestone, prerequisite proofs (if staged), and result artifact. The chapter tables are the
  source for `docs/architecture/assistant-plan/contracts.md` built by `V.1`. Each row has one
  complete-proof owner; a row needing multiple proofs closes when **all** run. Match job/test IDs
  exactly, including crate/target where names could collide. An ignored, not run, missing or failed
  proof cannot pass a due milestone. Compare recorded revision and target to the candidate.
- **Process crash driver:** the engine's `test-support` code names durable boundaries, signals
  that the writer acknowledged the commit, and parks until the driver proceeds or kills the test
  process. Each case runs on its own temporary database, fake ports and controlled time; restart
  reopens the exact database with fresh in-memory state. Opt-in controls are absent from release,
  including release with `test-support` requested.
- **Scenario and evidence:** `tests/vm/scenarios/` specifies fixture, action and expected
  display, state and outside receipt. Save the script verdicts, bounded diagnostics, sanitized
  captures and identity of the build/guest. Screenshots and a computer-use narrative do not
  establish engine state; require independent script evidence. Real modes do not keep raw secrets,
  mailbox contents or an unsanitized copy of production data.
- **Parity:** compare an approved `develop` baseline plus explicitly accepted changes to the
  candidate. The `None` path of each shared seam has the same order, outcomes, provider/auth
  behaviour and release inventory. Each configured seam also needs a positive-path proof.

## Ordered PRs

The estimates count authored additions/deletions including tests. Integrator-only write scopes
are marked below; all other scopes are separate worktrees. `V.4` first lands in M3; add its
subsequent scenarios at the milestone that has the exercised behaviour rather than delaying the
M3 rig or treating a skipped future scenario as passed.

| Unit / milestone / branch / lines | Depends on | Scope and fixed/consumed interface | Evidence / done when |
| --- | --- | --- | --- |
| `V.1a` M0 `test/assistant-contract-inventory` 220–390 | None | `scripts/ci/check-assistant-contracts.*`, its fixtures, and `docs/architecture/assistant-plan/contracts.md`. Read chapter proof rows and general package dependencies; compare exact contract row inventory, owners and milestone order; check cycles and missing dependencies. If the matrix is too large alongside the checker, land it as its own generated artifact. | `contract_inventory_rejects_missing_duplicate_and_cyclic_rows`: synthetic missing/mislabeled/duplicate rows and graph errors each fail; source inventory matches recorded rows. |
| `V.1b` M0 `test/assistant-contract-verdicts` 220–360 | `V.1a` | `scripts/ci/assistant-proof-results.*` plus integrator-only CI wiring. Normalize actual unit/integration/API outputs and build step IDs; bind VM/host evidence manifests to the release candidate. Validation mode imports outcome, not test enumeration. | `contract_gate_rejects_unrun_ignored_failed_or_wrong_revision`; ready/partial cases show future milestones do not fail current pull requests. |
| `V.5a` M0 `test/withnav-parity-command` 220–380 | `Z9.1` | `scripts/ci/withnav-parity.*`: one invocation for fixtures, comparison and artifact summary; CLI/HTTP/SSE, loop/permission/bus, provider and release records; wrap repository checks without duplicating their test logic. | `withnav_parity_detects_outcome_order_and_release_drift`: mutate each fixture class and verify the nonzero verdict; identical normalized output passes. Shared PRs use this gate before merge. |
| `V.3a` M0 `test/assistant-vm-desktop` 220–380 | `S4` | `nix/vm/{assistant,desktop}.nix`, integrator flake entry, `tests/vm/boot.*`: local KVM, plain systemd service using an explicit artifact built from the pinned POC checkout, not a `develop` crate. No hidden dependency on `Z9.2d`. | `assistant_vm_boot_pairing`: guest boots and pairs three times, with separate browser state and script-confirmed session. |
| `V.3b` M0 `test/assistant-vm-mailbox` 220–390 | `V.3a` | `nix/vm/mailbox.nix`, `tests/vm/fixtures/mail/`: pinned Thunderbird/extension and profile, local mailbox and disposable fixture delivery; real service and reconnect. | `assistant_vm_thunderbird_reconnect`: inserts one fixture, sees it through connector, restarts Thunderbird and checks again. |
| `V.3c` M0 `test/assistant-vm-time-and-modes` 220–380 | `V.3a` | `nix/vm/test-services.nix`, `tests/vm/{guest_time,guest_power,real_mode}.*`: recorded fakes, explicit guest wall/monotonic clocks, cut/restart, isolated real-mode credential input. | `assistant_vm_clock_and_power_are_observed`; fake mode needs no external credentials; power and clock evidence distinguishes a wall jump from elapsed monotonic time. |
| `V.2a` M1 `test/assistant-engine-fake-ports` 220–380 | `Z9.4` | `crates/assistant-engine/src/test_support/{clock,ports}.rs`: fake time, scripted decision/model responses with counters, actuator modes success/failure/timeout/accepted-then-timeout. | `recording_actuator_distinguishes_ambiguous_delivery`; counters independently expose receipts and attempted calls; no test-only surface in release. |
| `V.2b` M1 `test/assistant-crash-driver` 240–390 | `V.2a` | Engine `src/test_support/crash_points.rs`, `tests/common/process.rs`, helper binary gated for testing; real process signal, storage reopen, before/after-commit fixtures. | `sigkill_reopens_same_engine_db`: the process dies at an acknowledged boundary and the fake receives the expected count after recovery. Zoom 1 owns the per-effect cases. |
| `V.2c` M1 `test/assistant-fake-service-recorder` 240–390 | `V.2a` | `tests/fixtures/services/`: shared HTTP record/replay harness with Telegram, Thunderbird JSON-RPC and deterministic model/decision service profiles. Add milestone-specific wire fixtures with the adapter PRs. | `fake_services_record_requests_independently`: test service sees authenticated fake calls and holds receipt counts across an engine restart, never emitting real traffic. |
| `V.4a` M3 `test/assistant-vm-scenario-runner` 240–390 | `V.3`, `Z9.7` | `tests/vm/{driver,scenarios}/`: scenario schema, test-driver assertions, desktop gesture adapter and artifact manifest. VM mailbox pairing uses today's rig and new engine. | `scenario_runner_requires_all_applicable_evidence`: wrong page text or extra outside receipt fails even when SQL state is right; missing evidence cannot pass. |
| `V.4b` M3 `test/assistant-vm-mail-to-kanban` 220–390 | `V.4a`, `Z10.8`, `Z4.2` | `tests/vm/scenarios/mail*/`: invoice, receipt and rejected mail; Thunderbird restart, unchecked source and kill during admission. | `vm_invoice_receipt_closes_waiting_task_once`, `vm_rejected_mail_never_creates_run`, `vm_mail_batch_crash_does_not_advance_cursor_partially`. |
| `V.4c` M4 `test/assistant-vm-two-surface-cards` 240–390 | `V.4a`, `Z10.3`, `Z10.10` | `tests/vm/scenarios/{cards,telegram_doubt}/`: signed-in owner, exact content parity, ambiguous receipt presents the two candidates, answer competition and ambiguous send; dedicated Telegram smoke separate from repeatable fake. | `vm_two_surface_answer_applies_once`, `vm_ambiguous_receipt_selects_one_candidate`, `vm_telegram_unknown_never_resends`. |
| `V.4d` M5 `test/assistant-vm-secret-entry` 180–340 | `V.4a`, `Z6.5`, `Z9.9`, `Z10.7` | `tests/vm/scenarios/secret_entry/`: paired one-time entry, synthetic canary first, key missing then recovered. The real provider step is permitted only after both engine and integrated synthetic scans pass. | `vm_secret_entry_keeps_value_out_of_artifacts`, `vm_missing_vault_key_pauses_model_calls`. |
| `V.4e` M6 `test/assistant-vm-definition-lifecycle` 240–390 | `V.4a`, `Z10.11`, `Z9.9` | `tests/vm/scenarios/{lifecycle,persona_topic}/`: author, simulate, show exact diff and approve, drain, roll back to new version; create persona with topic. | `vm_draft_simulation_drain_rollback`, `vm_persona_creation_maps_topic_once`. |
| `V.4f` M7 `test/assistant-vm-unattended-time-input` 230–380 | `V.4a`, `Z7.6`, `Z10.13` | `tests/vm/scenarios/{signed_input,schedule}/`: coordinator connection, signed test event, missed digest, quiet hours and DST. | `vm_coordinator_connects_signed_event_source`, `vm_missed_digest_fires_once_at_catchup`. |
| `V.4g` M7 `test/assistant-vm-operations` 230–390 | `V.4a`, `Z10.12`, `Z4.8`, `Z9.11` | `tests/vm/scenarios/{settings,restore,incidents}/`: settings revision, budget pause, failure notice, backup restoration and disk floor. | `vm_restore_never_resends`, `vm_disk_floor_refuses_admission`, `vm_stuck_run_reports_one_incident`, `vm_budget_pause_notifies_owner_once`. |
| `V.4h` M9 `test/assistant-vm-extension-surface` 200–340 | `V.4a`, `Z8.8c` | `tests/vm/scenarios/extension/`: creation, owner test gesture, review and approval fixtures. Demo with fake launcher in VM; no VM result can stand for host probe. | `vm_extension_creation_requires_owner_and_probe` passes; host scenario repeats on currently verified fingerprint. |
| `V.6a` M8 `test/assistant-release-acceptance` 220–380 | `V.4`, `Z9.11`; M1–M7 complete; schema squash | `tests/release/assistant/` and `nix/assistant-deployment.md`: release identity, VM smoke and manual host evidence. Replay migration/newer-schema/restore on the squashed schema; exercise real gateways only in dedicated test routes. | `assistant_release_no_extension_path_before_host_probe`, `assistant_release_squash_preserves_storage_contracts`, `host_secret_artifact_scan`, host backup and Thunderbird restart evidence. |
| `V.6b` M8 `test/assistant-deployment-observation` 160–300 | `V.6a`; host deployment verified | `tests/release/assistant/observation.*`: daily redacted evidence summary for seven calendar days; outside receipts, stuck `dispatching`, incidents, writer queue delay and WAL size against M7 baselines. | `assistant_deployment_daily_checks` ran each day; gaps, unacknowledged incident duplicates or a repeated send prevent acceptance. N2 remains off. |

## Fakes and fixtures

The table's later `V.4` rows are named scenario follow-ups, not distinct milestones of the
`V.4` package: its runner and initial cases close at M3 as required by the general plan. Each
follow-up lands only with its feature. No reopen of the M3 package is required.

- Start from the harness's `crates/withnav-harness/src/session/test_points.rs`, provider scripted
  SSE support, `crates/assistant/tests/api.rs` router construction, and the process-oriented
  `tests/common/` fixtures. Reuse the seam shape or fixture; don't add a harness or HTTP dependency
  to pure engine tests. Move mail fixtures from `crates/assistant/tests/mail_gateway_fake.py` and
  `invoice_journey_fake.py` where reusable.
- Pair each real process kill with a state checkpoint and outside fake counter: admission atomic
  with derived runs; commit 1/2 ambiguity; card answer atomicity; workflow activation/drain; and
  restore refusal to resend. Do not infer a send from a locally committed row.
- Retain exact evidence for N0 fixtures and N1 output limits: boundary-size output, oversized
  declaration, oversize streaming/serialization, cancellation and independent worker progress.
  Host N2 checks use a separate evidence owner; a fake does not prove real isolation.

## Contract coverage

The ten zoom files assign the 244 Checks rows. This chapter adds no zoom contracts and does not
change their proof milestones. It supplies their shared collectors and records acceptance at these
integration boundaries:

| Gate | Verdict to record | Evidence owner |
| --- | --- | --- |
| M0 | Existing WithNav baseline, validated build boundaries, investigation verdicts with explicit gaps, VM rig evidence | `Z9.1`/`Z9.3`, `V.1`/`V.3` |
| M1–M2 | Real kill/reopen; actor/role/lock/notices proven without a surface; seam off/on parity | Unit owners, `V.2`, zoom 9 |
| M3–M7 | Declared scenarios and due rows **ran and passed**; spec gaps affecting the gate closed | Scenario owner per `V.4` slice and milestone integrator |
| M8 | Release on real host, backups and secrets fenced, no N2 execution, seven-day record | `V.6` and the host operator |
| M9 | Isolation at current fingerprint, then test/approve/invoke; lease and restart disable/teardown evidence | zoom 8 and the host operator |

## Reuse and retirement

WithNav parity does not inherit any JSONL or SSE result by title alone: fixtures pin content and
ordering. Use the POC ledger in [zoom 9](09-software-architecture.md) to keep proofs for exact owner
approval, ambiguous effects, mail atomicity, Telegram routing, single-use pairing and directory
separation. Keep replay fixtures for simulation; retire invoice-only implementation assertions
only after their product invariant has a named replacement or a documented no-longer-applicable
reason. The premature or fixture-only definition loader never survives into the release image.

## Handoffs and parallel work

- Start `V.1a` in parallel with `Z9.1` and `S4`; they write separate checker, fixture and rig
  scopes. `V.5` consumes the baseline and `V.3` consumes `S4`, not each other. The M0 integrator
  serializes CI and flake registration.
- The M1 engine lanes consume `V.2` via a stable clock/port/crash interface; the engine's feature
  tests own their individual invariants. Adapter lanes supply fake profiles without changing the
  process driver. VM evidence is evaluated against the integrated milestone build.
- The M3–M9 scenario worktrees write disjoint scenario directories; each reuses the runner and
  records its own revision. The only shared writer updates scenario registration and artifact
  aggregation. The M8 host gate waits for all earlier milestones and records the exact schema
  squash and release build; M9 cannot borrow its host result as proof of isolation.

## Milestone interface PRs and decisions

The listed branch is owned by that milestone's integrator, not the feature lanes. These interface
units refine the package slices; they do not move a package in the general plan. Upstream types
needed in the same milestone are declared on the interface branch or consumed from the first slice,
never from the downstream proof. Each PR adds a compile/serialization or ownership test for its
shape. Budget 100–240 authored changed lines per row; integrate larger implementation elsewhere.

| Before | Branch; prerequisites | Exclusive interface scope and proof |
| --- | --- | --- |
| M1 | `feat/assistant-core-interfaces`; `Z9.3` | Engine store/port and core transition signatures, permit, executor registration and migration ledger; compile a fake actuator and admission/claim/checkpoint calls without SQL types outside `store/`. |
| M2 | `feat/assistant-session-interfaces`; M1 gate, `S3` readiness | Persona ports, typed tool schema and card input; compile a scripted session. The gate trait itself is in `Z9.5`, not a parallel harness edit. |
| M3 | `feat/assistant-web-interfaces`; M2 gate | Route classes/list-item DTOs/change-log shape; round-trip one list/delta and reject an unclassified route. |
| M4 | `feat/assistant-approval-interfaces`; M3 gate | Card binding, change record and retained Telegram table mapping; stale binding and schema fixture tests. |
| M5 | `feat/assistant-runtime-interfaces`; `Z9.3`, `Z2.2`, S1 record | N1 frames/vault handles; golden frames and no `Debug`/serialization of a key value. The separate harness credential trait is owned by `Z9.9a`. |
| M6 | `feat/assistant-lifecycle-interfaces`; M5 vault/model gate and M4 creation | Definition variants and step-session request/usage; compile a scoped step fake and serialize only declared tools. |
| M9 | `feat/assistant-extension-interfaces`; `Z3.1` for early schema work | Frame, launcher message and operation description registrations; golden frames and crate-edge check. Runtime activation remains behind the actual probe. |

Critical-path decisions have a latest merge point, rather than a calendar date the proposed
schedule cannot guarantee: zoom 4 authors active-time/fencing and zoom 9 co-reviews it before
`Z4.4b`/`Z9.6b`; zoom 3 authors built-in authority before `Z3.6` and rechecks digest coverage before
`Z10.13a`; zoom 7 authors the mail shape before filter/extraction in `Z7.3`; zoom 2 authors replay
retention with zoom 10 review before the M3 stream route is registered. The pilot routes these
amendments; don't start dependent production work on an undocumented answer.

### Harness readiness before the seam

`S3` is a read-only result plus a remaining M0 readiness experiment, not a completed integration
test. On the pinned harness checkout, the harness owner runs a scripted tool that waits on a
controlled clock, compares review/no-review at the default and proposed host watchdog settings,
and confirms a Stop is boundary-oriented. Park a streamed turn, kill and inspect the durable
transcript; resume an actor and check hook registration and child composition. Record input,
configuration, actual outcomes and remaining assumptions before `Z9.5a`. This is done outside
the shipping branches. Gate counts, live revocation and the actual card path cannot be proved
before the seam exists; the respective M2 implementation PRs and end-to-end gate own them.

### Shared transaction edits

The M1 integrator is sole writer of `assistant-engine/src/store/effects/{begin,settle}.rs` and the
cross-domain admission/checkpoint entry points. Storage owns schema and typed transaction
primitives; rights owns pure decisions and the permit boundary; disk floor owns measurement
and refusal policy; kanban owns lock decisions. The integrator connects them at `Z1.4a` and
adds task fencing at `Z4.4a` sequentially. The same rule applies to approval/activation (zoom 3),
token consume with vault write (zoom 6), and settings audit (zoom 10). HTTP glue for secret entry
is zoom 10 only. Owner identity primitives are zoom 6; binding to Telegram updates and card
answers is zoom 10. These are separate files and PRs, not permission for two lanes to edit one
transaction.

## Independent review

One read-only cross-model review was run on 2026-12-08 by Claude Fable 5.2
(`omniroute-anthropic/cc/claude-fable-5-2`). Verdict on the draft: **rework**. It read all eleven
plans, the general plan's gates and package breakdown, all ten Checks tables, the three
investigation reports and selected spec/code excerpts. It confirmed the 244-row inventory and
92-package coverage; it did not run product tests, VM scenarios or a host probe.

| Finding | Disposition in these plans |
| --- | --- |
| Proofs did not join across chapters or were assigned before their real prerequisites. | Standardized each row to one primary proof, layer, milestone and exact PR owner. Reused matching proof IDs at receiving PRs. Moved real crash, host task, guarded-send, pricing, input and isolation proofs to PRs that have the implementation; earlier fixtures are not equivalent proof. |
| M8 implicitly needed M9; early VM rig implicitly needed a POC on `develop`. | Added the launcher-free disabled-status slice to M7 for M8 and kept the M9 host gate separate; M0 VM rig boots an explicitly pinned existing-POC build. |
| Review size and retirement were undercounted. | Measured the landing diff, documented the POC import size exception and M0 re-estimation gate, and added a disposition ledger covering 232 Rust and 46 web declarations. Kept tests with the owning feature and split overloaded areas (engine checkpoint/streak, coordinator, N0 checker/evaluation, tool gate, N2, Telegram). Other budgets remain estimates to check against the actual diff. |
| Trial scope, watchdog readiness and secret gates needed sharper wording. | Kept N0/N1 trial PASS, identified the unmeasured production parser/evaluator work and artifact retention, scheduled missing S3 probes before the seam, and placed the synthetic artifact scan before the first valuable key. M7 then adds backup evidence. The VM isolation tier does not enable N2. |
| Shared interfaces and unresolved decisions lacked clear ownership. | Listed milestone interface branches and single-writer transaction scopes; set latest merge points and decision owners, without settling unresolved product policy. Added missing receipt-choice and budget-pause scenarios. |

The author integrated the findings and checked the plans locally; the revised text was **not**
sent for a second independent review. These documentary checks do not establish implementation
or deployment readiness.
