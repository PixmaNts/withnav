# 01 Execution core implementation plan

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 1](../assistant-tech/01-execution-core.md) and `crates/assistant-engine/src/workers/`.

## Scope and open decisions

Implements [execution core §§1–10](../assistant-tech/01-execution-core.md), product §§2.3, 4 and 6.5, ADRs
0017/0018. It creates runs and guarded effects; storage, cards, personas and transport belong to their
respective owners. This plan orders the proposed design, not an approval to change it.

- **Before M2:** zoom 4 and the harness-seam owner must resolve active-time accounting and watchdog integration
  in a specification amendment. The 2026-12-08 harness reading found that a 50-minute native call triggers the
  default 300-second watchdog's stalled review; Stop is boundary-oriented, not an in-flight kill. Whether the
  host changes its watchdog interval or uses another specified mechanism is not decided. `Registry::dispatch`
  directly awaits native calls (zoom 9); prove the full path under a controlled clock.
- **Before M3:** source owner specifies mail fields/extraction. S5 must prove reliable negative Sent
  verification before mail can be classified verifiable; otherwise it is non-idempotent and a doubt is never
  resent.
- Built-in coordinator installation/upgrade is pending a specification amendment before M2; never silently
  bypass release approval. S1's report supports the Python/Monty leads but the owner/ADR decision remains
  required.
- Harness transcript durability is a **per-turn snapshot** guarantee: a crash in a streamed turn leaves no
  partial assistant message in the durable transcript, with the interrupted turn absent; it is not proof about
  every possible store write.

## Interfaces and ownership

M1 integrator fixes plain domain values in `assistant-core` and `assistant-api`, and `assistant-engine` ports
with `Z2.1`/`Z2.2`: `admit_batch` returns per-event admission outcomes; `claim_next` returns run identity,
generation, expiry and allowance; `checkpoint` accepts that fence plus node/iteration/result/next/remaining
allowance; `begin_effect` atomically checks rights, fence and disk floor and returns refusal or a non-forgeable
`Permit`; `settle_effect` atomically saves outcome, node result and checkpoint. Store owns all transactions and
SQL; no SQLite type escapes `store/`. These are proposed function names and shapes for the M1 interface PR, not
existing APIs.

A statically matched step-kind dispatch at the engine root delegates to one executor file per kind/group.
`StepExecutor` receives typed node, context and ports and returns a typed result, wait, or terminal error. The
integrator registers implementation and validation support together; there is no dynamic plugin registry or
executor fallback. Batch admission, card/child parking and result delivery use single store-owned transaction
entry points; never share a transaction handle with executors. Effect keys include run/node/iteration/attempt;
retries reuse key and mail Message-ID as specified. The shared gate and host adapters are separate `Z9.5`/`Z9.6`
work, not engine edits.

## Ordered PRs

Sizes are estimated authored added+deleted lines including tests, not elapsed effort; re-slice before review if
~400 is exceeded. All package prerequisites below reproduce general §10; split siblings merge in suffix order.
All listed files are under their new crates; integrator handles roots, dispatch, manifests, migrations and
cross-domain transaction assembly (§5.2).

| PR / milestone / branch | Scope, interface, test and done evidence | §10 package prerequisites |
| --- | --- | --- |
| `Z1.1` M1 `feat/assistant-run-rules` (~300) | `assistant-core/src/execution/`: run, claim and effect transition tables/classes; unit `run_effect_transition_table` exhaustive | `Z9.3` |
| `Z1.2a` M1 `feat/assistant-admission-identity` (~350) | `assistant-engine/src/admission/`, integrator-owned `store/admission/` entry point: auth/freshness recheck and digest duplicate/conflict; `admission_deduplicates_and_conflicts` real SQLite | `Z1.1`, `Z2.2`, `Z3.1`, `Z7.1` |
| `Z1.2b` M1 `feat/assistant-admission-fanout` (~350) | atomic fan-out, held runs, per-batch callback; `admission_fans_out_and_releases_held` and kill-before/after test | same; after `Z1.2a` |
| `Z1.3a` M1 `feat/assistant-worker-claims` (~350) | `assistant-engine/src/workers/`, store claim: oldest eligible, generation fencing, concurrency; `claim_generation_fences_superseded_worker` | `Z1.2`, `Z9.4` |
| `Z1.3b` M1 `feat/assistant-worker-checkpoints` (200–360) | `workers/checkpoint.rs`: atomically save node result, next step and persisted allowance. `restart_resumes_each_checkpoint` with SIGKILL. | `Z1.3a`, `V.2b` |
| `Z1.3c` M1 `feat/assistant-worker-timeouts` (180–350) | `workers/{timeout,retry}.rs`: deadline, retry, failure branch and cancellation; `node_timeout_retries_then_takes_failure_branch`, with remaining allowance checked on each attempt. | `Z1.3b` |
| `Z1.4a` M1 `feat/assistant-effect-commit` (~400) | `assistant-engine/src/effects/`, integrator-owned `store/effects/` commit-1/2 entry points: guarded begin/settle, no I/O in transaction; `effect_commit_is_atomic` and `actuator_requires_permit` | `Z1.3`, `Z6.2`, `Z4.1`, `Z2.5` |
| `Z1.4b` M1 `feat/assistant-effect-recovery` (~400) | recovery classification and unique incident; `doubt_recovery_by_effect_class` counts remote deliveries; required proofs: `accepted_timeout_never_double_sends`, `verifiable_mail_retries_only_confirmed_absent`. | same; after `Z1.4a` |
| `Z1.4c` M1 `test/assistant-execution-durability` (150–280) | Engine `tests/execution_durability.rs`: `schema_atomic_commits_survive_kill` exercises actual admission, checkpoint and effect transactions; `disk_floor_blocks_both_boundaries` proves no admission or effect dispatch and no external receipt below the floor. | `Z1.4b`, `V.2b` |
| `Z1.5a` M1 `feat/assistant-programmed-flow` (~350) | `assistant-engine/src/steps/`: branch/loop and bounded iteration; `loop_restart_preserves_iteration` | `Z1.3`, `Z3.2`, `Z4.1` |
| `Z1.5b` M1 `feat/assistant-programmed-actions` (~350) | tool/output/task create/update executors through ports; `programmed_actions_checkpoint` | same; after `Z1.5a` |
| `Z1.6a` M1 `feat/assistant-workflow-failure-streak` (190–350) | `workers/failure_streak.rs` plus integrator's terminal transaction: invalidation and one incident; `failure_streak_excludes_nonfailures`, `revoked_refusal_never_increments_streak`. | `Z1.4` |
| `Z1.6b` M1 `feat/assistant-run-history` (180–350) | `history/{projection,metrics}.rs`: bounded history, sensitive data and spans/counters; `history_preserves_state_without_sensitive_payload` and `run_and_node_timings_are_recorded`. | `Z1.6a` |
| `Z1.7a` M2 `feat/assistant-workflow-calls` (~350) | child sync call, depth ≤5, parent releases worker; `nested_calls_release_workers`; required proofs: `allowance_survives_restart_children_retries`. | `Z1.4` |
| `Z1.7b` M2 `feat/assistant-persona-calls` (~350) | caller/request identity and arguments hash, background attachment, sync continuation; `run_and_request_uniqueness` (including distinct callers), `sync_caller_death_reuses_request` with fake session; `Z9.6b` owns real-harness proof | same; after `Z1.7a` |
| `Z1.8a` M2 `feat/assistant-card-records` (~350) | `assistant-engine/src/cards/`: deadline, bound request, one-answer CAS; `card_single_answer_after_restart` | `Z1.7`, `Z7.7` |
| `Z1.8b` M2 `feat/assistant-run-waits` (~350) | park child/card without worker, queued turn retained, ask refusal; `queued_runs_keep_order_across_wait` | same; after `Z1.8a` |
| `Z1.9` M3 `feat/assistant-model-steps` (~350) | `decide` and tool-free `llm`, schema retry and accounting via port; `model_checkpoint_controls_retries`; required proofs: `cancellation_preserves_effect_and_cuts_model`. | `Z4.5` |
| `Z1.10` M5 `feat/assistant-transform-step` (~250) | N1 via worker port, result/limit failures; `n1_step_limits_exact_and_over`, `n1_invalid_result_no_checkpoint` | `Z5.3` |
| `Z1.11` M6 `feat/assistant-session-steps` (~350) | tool-enabled `llm` and `agent` via `Z9.10` port, interrupt recovery; `agent_restart_respects_effects` | `Z9.10` |
| `Z1.12` M7 `feat/assistant-schedule-step` (~250) | scheduler port emits a future event, checkpoint atomically; `scheduled_step_emits_once` | `Z7.8` |

Integration checkpoints, not extra §10 edges: the first process-kill proof PR waits for `V.2b` (after `Z9.4`,
independent of engine behaviour); see zoom 2 for phased storage proof; queued-card order becomes fully testable
only after `Z1.8`; persona death recovery needs `Z9.6` in M2; mail batch atomicity needs `Z7.2` in M3; actual
Telegram double answers need `Z10.3` in M4; the S5-dependent verifiable case needs a proven connector. None
blocks the earlier partial package or changes the milestone graph.

## Fakes and fixtures

Use V.2 controlled monotonic/wall clock, recording actuator (success, definite failure, accepted-then-timeout),
counting model/decision, named commit park points, temporary real SQLite and SIGKILL process harness. Add
loop/queued-parent/child graphs and source digest fixtures; verify outside receiver counts, not only database
states. Mail fake distinguishes positive, reliable negative and inconclusive verification. Test cards via fake
surface in M2; both real surface adapters in M4.

## Contract coverage

Source: [zoom 1 §10](../assistant-tech/01-execution-core.md#10-checks-contracts-this-zoom-must-prove). Tests are
planned. The primary proof closes the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 01 | An event is admitted once per (source, id); different content under the same id is a conflict | `admission_deduplicates_and_conflicts` | engine integration | M1 | `Z1.2a` | — |
| 02 | Each subscribed workflow gets one run per event, including while disabled (held) | `admission_fans_out_and_releases_held` | engine integration | M1 | `Z1.2b` | — |
| 03 | Mail checkpoint and dispositions advance together | `mail_batch_crash_atomic` | process kill | M3 | `Z7.2c` | — |
| 04 | Two workers never advance the same run; a superseded worker cannot write | `claim_generation_fences_superseded_worker` | engine integration | M1 | `Z1.3a` | — |
| 05 | `queued` mode keeps admission order, including across a card wait and a failed run | `queued_runs_keep_order_across_wait` | engine integration | M2 | `Z1.8b` | — |
| 06 | Nested calls never starve the pool | `nested_calls_release_workers` | engine integration | M2 | `Z1.7a` | — |
| 07 | A queued workflow calling itself is refused at validation | `queued_call_cycle_is_rejected` | unit | M1 | `Z3.2b` | — |
| 08 | A run resumes at every node boundary without redoing a committed node | `restart_resumes_each_checkpoint` | process kill | M1 | `Z1.3b` | — |
| 09 | A loop resumes at the right iteration | `loop_restart_preserves_iteration` | process kill | M1 | `Z1.5a` | — |
| 10 | A committed model result is never requested again; an uncommitted one is | `model_checkpoint_controls_retries` | process kill | M3 | `Z1.9` | — |
| 11 | A crash between outcome and checkpoint cannot happen (one commit) | `effect_commit_is_atomic` | process kill | M1 | `Z1.4a` | — |
| 12 | A revoked refusal is neither a doubt nor a streak outcome | `revoked_refusal_never_increments_streak` | engine integration | M1 | `Z1.6a` | — |
| 13 | A timeout followed by a retry sends at most once | `accepted_timeout_never_double_sends` | engine integration | M1 | `Z1.4b` | — |
| 14 | No effect in doubt is blindly resent; only unresolved outcomes produce an effect incident | `doubt_recovery_by_effect_class` | process kill | M1 | `Z1.4b` | — |
| 15 | A verifiable mail is resent only on "confirmed not sent" | `verifiable_mail_retries_only_confirmed_absent` | engine integration | M1 | `Z1.4b` | fake-class semantics only; run equivalent connector proof if S5 confirms a reliable negative |
| 16 | A card is answered and applied at most once | `card_single_answer_after_restart` | engine integration | M2 | `Z1.8a` | M4 cross-surface regression `cross_surface_card_race_accepts_once` (`Z10.3a`) |
| 17 | A synchronous call survives the caller's session dying, and a repeated request returns the same run | `persona_sync_request_rejoins_after_session_death` | host integration | M2 | `Z9.6b` | — |
| 18 | The execution allowance survives a restart and covers children and retries | `allowance_survives_restart_children_retries` | process kill | M2 | `Z1.7a` | — |
| 19 | Cancellation never cuts an effect; a model call without tools is cut at once | `cancellation_preserves_effect_and_cuts_model` | engine integration | M3 | `Z1.9` | — |
| 20 | Three failed or timed-out runs make the workflow invalid; cancellations and outside outages do not count | `failure_streak_excludes_nonfailures` | engine integration | M1 | `Z1.6a` | — |

## Reuse and retirement

Replace fixed invoice runtime with two definitions; stop starting it M3 and delete M4 (`Z9.8`). Carry
exact-version/owner grant safety from `workflow/mandate.rs` to `Z6.1`/`Z3.3`; carry
`workflow/tests.rs::reviewed_toml_is_what_executes` as hash-binding behaviour, not TOML-specific mechanics.
`ask/tests.rs::an_interrupted_turn_with_effects_is_reported_unknown_not_rerun` is covered by `Z4.4` recovery and
effect-doubt tests; keep its safety assertion before deletion.
`workflow/edit/tests.rs::draft_survives_restart_replays_real_input_and_leaves_old_reminders_pinned` contributes
recorded facts to M6 simulation, not its obsolete fixed-invoice execution or old rollback semantics. The old
fixed step-sequence assertions retire only after their replacement contracts pass. See the zoom 9 retirement
inventory for other suites; the M4 integrator verifies per-test evidence.

## Handoffs and parallel work

`Z2.2` gives atomic storage and `Z6.2` the permit; `Z7.1` supplies envelope, `Z3.1` pinned definitions, `Z9.4`
ports. `Z4.1` gives incident/task values; `Z7.7` deadline rules. Deliver stable checkpoint and parked-run APIs
to `Z4.3`/`Z9.6`, card primitives to `Z3.3`/`Z10.3`, execution hook to `Z5.3`, scheduler hook to `Z7.8`.
Independent core, storage and validation lanes can begin after scaffold; no feature lane edits shared roots or
migration ordering. Each PR requires G1; milestone closes only on executed contract results and demonstration,
not estimates.
