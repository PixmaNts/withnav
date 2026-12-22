# 04 Kanban and dispatcher implementation plan

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 4](../assistant-tech/04-kanban-and-dispatcher.md), [ADR 0028](../../adr/0028-waiting-tasks-across-runs.md) and [ADR 0029](../../adr/0029-automatic-tasks.md).

## Scope and open decisions

Implements [kanban and dispatcher §§1–8](../assistant-tech/04-kanban-and-dispatcher.md), product §§4.4–4.5 and
5–6, ADR 0017. Tasks are the single background wake path; owner messages are separate. The deterministic
dispatcher has no rights, and only it moves a task to running.

**Before M2:** owner and zoom 4/9 authors must amend the specification for active-time accounting and watchdog
integration while a synchronous workflow card is pending. Parked card time is not active work, and fenced lock
renewal continues; active work must remain bounded even when a model hangs. A read-only harness report found a
50-minute pending native call will be reviewed as stalled at the default 300-second watchdog interval; Stop is
boundary-oriented, so it does not kill that call mid-effect. Select and prove a watchdog configuration or other
specified mechanism; no silent heartbeat/timeout redesign. Native dispatch awaits directly in
`Registry::dispatch`; the controlled-clock test still proves the whole call lives through the wait. Crash
transcript assertion is limited to the durable per-turn snapshot: interrupted turn absent, no partial assistant
message; not a universal assertion over every write path.

Built-in coordinator installation/upgrade remains a pending spec decision before M2 (`Z3.6`); no release bypass.
The order of startup settlement, sweep and watchdog is fixed operationally below but all three share one
transactional CAS; no priority can replace the unique incident constraint. Do not count acceptance of the
read-only seam report as S3's runtime proof.

## Interfaces and ownership

M1 integrator fixes task identity, creator provenance, actor/state transition table, revision, waiting keys,
typed owner/unassigned/persona assignee and lock `{owner,generation,expiry}` in `assistant-core`; SQL stays
inside `assistant-engine/src/store/`. `try_deliver(task, expected_revision, now)` atomically checks
enabled/budget/concurrency/assignee rights, reserves session and generation, stores the original usage bucket
and charges once; post-commit host starts `(task,generation)` and calls `mark_started` under the fence before
session work. `renew`, `finish`, and every persona write including effect commit 1 require the live lock
generation. Proposed operation names are interface-PR shapes, not existing functions.

Startup settles persisted running generations before admitting dispatch; afterward notification-driven scan and
30-second sweep race watchdog through the same generation-aware store settlement. Unstarted reservation releases
once and reverses its original bucket without a retry; started and no produced **or doubtful** effect may
redeliver at most twice; started with produced or doubtful effect blocks and creates one task incident per
`(task,generation)`. This task incident differs from the effect-recovery incident, which exists only for an
unresolved effect. Started reservations retain their charge. `finish` atomically changes task state, releases
lock and slot; missing finish gets one reminder then `blocked: no outcome`.

## Ordered PRs

Estimated authored added+deleted lines including tests, ~400 cap. Package prerequisite column is exactly general
§10; suffixes merge in order. Integrator alone edits module roots, migration order, workspace manifests/lock and
cross-domain transaction wiring.

| PR / milestone / branch | Paths, interface and done evidence | §10 package prerequisites |
| --- | --- | --- |
| `Z4.1a` M1 `feat/assistant-task-rules` (~300) | `crates/assistant-core/src/kanban/`: task fields, creator authority, actor transition matrix, revisions; `task_transition_actor_matrix` | `Z1.1`, `Z2.2` |
| `Z4.1b` M1 `feat/assistant-task-store` (~350) | `assistant-engine/src/kanban/`, `store/kanban/`: task persistence, CAS, incident identity; `task_revision_cas` | same; after `Z4.1a` |
| `Z4.2` M2 `feat/assistant-waiting-tasks` (~350) | indexed waiting search, N0 match none/one/several, update by revision; `parallel_receipts_close_once` | `Z4.1`, `Z1.5` |
| `Z4.3a` M2 `feat/assistant-dispatch-reservations` (~400) | transactional delivery, rights/concurrency, usage reservation, fake session port; `dispatch_race_delivers_once`; required proofs: `revoked_assignee_reassigned_to_coordinator`. | `Z4.1`, `Z1.4` |
| `Z4.3b` M2 `feat/assistant-dispatch-recovery` (~400) | startup, lost notification sweep, original-bucket reversal, reserve coordinator incident slot; `reservation_reversal_crosses_hour_once`; required proofs: `reservation_crash_recovers_one_session`, `restart_four_tasks_one_summary_incident`. | same; after `Z4.3a` |
| `Z4.4a` M2 `feat/assistant-task-locks` (~350) | engine lock renewal and fence values; integrator wires existing store mutations incl. commit 1; `expired_task_generation_refused_by_store`; full harness test in `Z9.6d` | `Z4.3` |
| `Z4.4b` M2 `feat/assistant-task-finishing` (~400) | finish, no-outcome reminder, bounded active duration, recovery CAS; `expiry_recovery_is_effect_aware_and_unique` | same; after `Z4.4a`, and spec amendment for time accounting |
| `Z4.5a` M3 `feat/assistant-persona-usage` (~350) | `assistant-engine/src/usage/`: token cost, unknown-price refusal, hourly/daily buckets, internal decision calls count but are not charged; `subcent_cost_exact_unpriced_refused`, `decision_usage_is_reported_and_internal_calls_counted_not_billed`; required proofs: `unpriced_model_is_refused`. | `Z4.4`, `Z9.6`, `Z10.6` |
| `Z4.5b` M3 `feat/assistant-persona-limits` (~350) | per-task ceiling, pause and hold linked workflows, DST boundary; `budget_limit_pauses_linked_workflows`; required proofs: `usage_buckets_across_dst`. | same; after `Z4.5a` |
| `Z4.6` M4 `feat/assistant-pause-notices` (~300) | one owner notice; fixed no-model coordinator notice through Telegram outbox; `pause_notices_are_once_and_fixed` | `Z4.5`, `Z10.4` |
| `Z4.7` M7 `feat/assistant-task-reminders` (~350) | suggestion expiry and digest exclusion; one scheduled reminder rechecks revision/due/assignee; `reminder_rechecks_task` | `Z7.8`, `Z10.4` |
| `Z4.8a` M7 `feat/assistant-run-watchdog` (~350) | bounded stuck-run detection, one incident, notify failure path; `watchdog_run_incident_once` | `Z1.6`, `Z3.4`, `Z4.6` |
| `Z4.8b` M7 `feat/assistant-incident-tools` (~350) | notify, disable/drain, cancel, pause, relaunch; direct fixed owner notice when incident cannot be handled; `incident_tool_actions_and_fallback` | same; after `Z4.8a` |

Integration checkpoints, not changes to §10: Z4.4's actual session renewal needs `Z9.6` host after the
engine-side port is merged; M2 end-to-end test must use the real harness with `Z1.8` and `Z9.5`, not a fake
alone. `Z4.2` several-match card path depends on `Z1.8` when integrated, while search/CAS can land earlier.
Notices require both `Z10.4` and Z4.5; digest exclusion at M7 also integrates `Z10.13`. Watchdog, startup and
sweep concurrency proof is run again after Z4.8 exists. These are gate checks, not added graph edges or
milestone changes.

## Fakes and fixtures

Use V.2 scripted session/model and controlled wall + monotonic clock; fake dispatcher notifications that can be
dropped/duplicated, session-start park points and a recording actuator with produced/doubtful/no-effect modes.
Race recovery actors using barrier-controlled transactions on real SQLite. Include original hour bucket in
reservation fixtures and DST fold/gap cases. Real harness M2 test parks a synchronous call on a card for 50
simulated minutes, checks continued fenced renewal without active-time growth, resumes, then separately hangs
active work past its bound; verify watchdog behaviour against the chosen amendment. Real SIGKILL and restart
tests supplement—not replace—clock fakes.

## Contract coverage

Source: [zoom 4 §8](../assistant-tech/04-kanban-and-dispatcher.md#8-checks). Tests are planned. The primary
proof closes the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 01 | Only the dispatcher moves a task to running; other actors follow the transition table | `task_transition_actor_matrix` | unit | M1 | `Z4.1a` | — |
| 02 | A task is delivered once, even with lost notifications or racing sweeps | `dispatch_race_delivers_once` | engine integration | M2 | `Z4.3a` | — |
| 03 | A crash after the delivery commit but before session start recovers one session without a second count | `reservation_crash_recovers_one_session` | process kill | M2 | `Z4.3b` | — |
| 04 | A stalled session resuming after expiry cannot write or start an effect | `expired_task_fence_refuses_write_and_effect` | host integration | M2 | `Z9.6d` | — |
| 05 | Lock expiry redelivers (at most twice) only if no effect was produced and none is in doubt; otherwise blocks with one task incident | `expiry_recovery_is_effect_aware_and_unique` | engine integration | M2 | `Z4.4b` | rerun with watchdog M7 `Z4.8a` |
| 06 | An unstarted reservation never charges twice | `reservation_reversal_crosses_hour_once` | process kill | M2 | `Z4.3b` | — |
| 07 | Restart with 4 running tasks yields one summary incident | `restart_four_tasks_one_summary_incident` | process kill | M2 | `Z4.3b` | — |
| 08 | A turn ending without `finish` is reminded once, then blocked | `missing_finish_reminds_once_then_blocks` | host integration | M2 | `Z9.6d` | — |
| 09 | Two receipt runs cannot close the same invoice | `parallel_receipts_close_once` | engine integration | M2 | `Z4.2` | — |
| 10 | Concurrency limits hold; the incident slot stays free; topic conversations are not counted | `dispatch_limits_reserve_incident_slot` | host integration | M2 | `Z9.6d` | — |
| 11 | A model missing from the price table is refused | `unpriced_model_is_refused` | engine integration | M3 | `Z4.5a` | — |
| 12 | A persona over budget is paused and the owner told once; a paused coordinator produces one fixed message | `pause_notices_are_once_and_fixed` | engine integration | M4 | `Z4.6` | — |
| 13 | A task whose assignee lost its rights goes to the coordinator | `revoked_assignee_reassigned_to_coordinator` | engine integration | M2 | `Z4.3a` | — |
| 14 | A suggestion past expiry is cancelled within one sweep and never appears in the digest | `digest_template_excludes_expired_suggestions` | engine integration | M7 | `Z10.13a` | — |
| 15 | A reminder is skipped or moved when its task closes or its due date changes | `reminder_rechecks_task` | engine integration | M7 | `Z4.7` | — |
| 16 | Day and hour boundaries hold across a daylight-saving change | `usage_buckets_across_dst` | engine integration | M3 | `Z4.5b` | — |

Additional M2 safety checkpoint not itself a row:
`persona_sync_call_survives_fifty_minute_card_without_false_stall` — host integration; owner `Z9.6`, with
`Z4.4b` and `Z1.8`; confirm no unexpected watchdog stop/review and a separate bounded-active-hang test.
`durable_snapshot_contains_no_partial_turn` belongs to the harness/host verification owner; no claim about
writes not inspected.

## Reuse and retirement

Adapt `ask.rs` dispatcher wake/recovery pattern; not its single-worker assumption. Carry
`ask/tests.rs::an_interrupted_turn_without_effects_is_asked_again` as safe redelivery, and
`an_interrupted_turn_with_effects_is_reported_unknown_not_rerun` as effect-aware blocking; both gain generation
fencing and doubtful-effect cases. Existing `a_one_pass_run_with_nothing_due_settles_what_a_stopped_server_left`
informs startup settlement, but one-pass POC mechanics retire once new recovery tests pass. Reuse harness
session service and next-turn delivery via host; session creation for new personas must work at runtime.
POC-only owner-conversation semantics move to `Z10.5`, not blindly to task dispatcher. Zoom 9 inventories all
suites; `Z9.8` records individual evidence before deletion in M4.

## Handoffs and parallel work

`Z1.1`/`Z2.2` supply transition and store foundations; `Z1.4` supplies guarded commit 1; `Z1.5` provides task
node; `Z3.6` provides approved persona versions, `Z6.3` live rights; `Z9.6` owns real sessions, renewal loop and
50-minute proof. `Z4.5` gives priced accounting to `Z1.9` and simulation `Z3.7`; `Z4.7` feeds `Z10.13` digest;
`Z4.8` uses lifecycle/drain in `Z3.4`. Kanban and shared-harness seam lanes may proceed separately after common
interfaces; milestone integrator owns their integration, roots and migration assembly. All PRs pass G1,
milestone closes only with passed named tests and its demonstration.
