# Plan 05: N0 and N1

> **Historical plan, 2026-12-08; not kept up to date.** The branches, files and test names it gives were
> planned, and many do not exist. Where to look now: [zoom 5](../assistant-tech/05-code-n0-n1.md), [ADR 0021](../../adr/0021-n1-worker-monty-supervised-process.md) and [ADR 0022](../../adr/0022-transform-step.md).

## Scope and open decisions

Implements technical specification 05 §§1–5, 7, product specification §2.2, ADR 0017; follows general plan §§5,
7.4, 8.3, 9–10. The 2026-12-08 S1 report says **PASS**: checked Python subset, 30/30 conditions and 15/15 Monty
transforms on 1.7.0. Its throwaway Python checker, not a production Rust evaluator, was tested; model output did
not exercise checker refusals, CEL was not executed, and killing a worker did not demonstrate another production
run progressing. Output cap was not supplied by Monty: the **engine must cap serialized results, prints and
diagnostics at 1 MB before buffering**. These are implementation tests, not established production behavior. Pin
Monty 1.7.0. Archive the trial fixtures with the ADR; choose the production parser before landing the checker.
Rust parser effort, Monty parser/type-checker fit and an N0 differential implementation were not measured.
Trial-derived `fields.items` must access the data key rather than a dictionary method; propose a spec amendment,
not an undocumented semantics change.

CI owner pins CPython reference and version in the test image and provides deterministic generated cases; the
runtime-closure identity remains a specification amendment before M5 (§8.3). Fallback only if the N1 decision is
reopened after failure: CPython needs the S2/launcher/deployment/host probe; no temporary in-process execution
or silent runtime retry. With the recorded pass, N1 has no N2 dependency.

## Interfaces and ownership

Integrator fixes schema-to-types, nullable/absent semantics, bounded expression AST, diagnostic path and step
id; `dates(now, timezone)` reference and pinned generator seed. N1 request: code text, JSON input, event `now`,
schema and capped limits; response: bounded serialized value/diagnostics, runtime/closure identity and timing.
Worker and engine each enforce independent limits; engine owns supervision and strict output validation, zoom 1
owns failure-branch/checkpoint. Integrator owns module roots, workspace and migration registration, generated
artifacts and wiring; no lane changes shared roots.

## Ordered PRs

Estimates are authored additions plus deletions including tests, not generated output; split again if measured
above roughly 400 lines. All prerequisites are §10 merge prerequisites; later integration checkpoints do not
change them.

| PR / milestone / estimate / branch | Scope, interface, prerequisites and done evidence |
| --- | --- |
| `Z5.1a` M1 90–180 `docs/assistant-n0-parser-choice` | Depends on `S1`, `Z3.1`. Compare a pinned Rust parser candidate with Monty's actual parse/type APIs on the archived AST/nullable fixtures. Core must not import the N1 runtime; choose the parser and checker ownership in the ADR. If the parser cannot fit the required grammar/dependency boundary, re-estimate before landing a checker; the trial did not decide the Rust integration. |
| `Z5.1b` M1 180–350 `feat/assistant-n0-subset` | Core `n0/{syntax,diagnostics}.rs` after `Z5.1a`: bounded conversion to subset AST; `n0_refusals_each_construct` and syntax bound tests. |
| `Z5.1c` M1 270–400 `feat/assistant-n0-type-checks` | Core `n0/{check,schema}.rs` after `Z5.1b`: optional guards, schema/type/path; `n0_guarded_optional`, `n0_unknown_or_type_path`. |
| `Z5.1d` M1 260–400 `feat/assistant-n0-evaluator` | Core `n0/{eval,value}.rs` after `Z5.1c`: bounded evaluation/value wrapper including Python arithmetic and data-key access. `n0_evaluator_bounded_no_ambient_access` passes. |
| `Z5.1e` M1 210–380 `feat/assistant-n0-date-parity` | Core `n0/dates.rs` and `tests/n0/` after `Z5.1d`: Python-reference dates and deterministic CPython comparison. `n0_cpython_differential` (ties, division, Unicode, missing/index errors and DST) and retained `instinct_builtin_flows_compile` pass. |
| `Z5.2a` M5 ~380 `feat/assistant-n1-frames` | `crates/assistant-api/src/n1/`, `crates/assistant-n1-worker/` and engine `n1/frames.rs`; depends on `S1`, `Z9.3`. Pin 1.7.0, implement bounded serialized streaming, process worker with frozen `now`; `n1_no_ambient_authority` and frame/output boundary tests pass. |
| `Z5.2b` M5 ~390 `feat/assistant-n1-supervisor` | engine `n1/`, after `Z5.2a`; pool, memory and wall-clock enforcement, replacement; `n1_worker_crash_isolated`, `n1_limits_exact_and_over`, `preprobe_pool_starts_monty_only` pass with another run advancing. Integration checkpoint for full step-failure proof is `Z1.10`, not a new prerequisite for `Z5.2`. |
| `Z5.3` M5 ~300 `feat/assistant-n1-examples` | core definition validation and engine `n1/examples/`; depends on `Z5.2`, `Z3.2`. Persist runtime identity and rerun all active examples before upgrade use. `n1_examples_pin_now`, `n1_upgrade_revalidates_all` pass; failed example blocks activation/upgrade. |

## Fakes and fixtures

Use `V.2` controlled clock, crash points and fake ports; deterministic schema/nullable matrices, generated
CPython oracle, boundary-size streams, synthetic transforms, fake worker crash and upgrade versions. Provide
CPython through the pinned CI image, not the production worker. Tests requiring OS limits run a real disposable
worker. No regex timing equivalence claimed across Monty and CPython.

## Contract coverage

Source: [zoom 5 §7](../assistant-tech/05-code-n0-n1.md#7-checks). Tests are planned. The primary proof closes
the row; follow-up regression or staged prerequisites are notes.

| Row | Contract | Primary proof | Layer | Milestone | PR owner | Notes |
| --- | --- | --- | --- | --- | --- | --- |
| 05-01 | Constructs outside the subset are refused at validation | `n0_refusals_each_construct` | unit | M1 | `Z5.1b` | — |
| 05-02 | Unguarded reads of optional fields are refused; guarded ones accepted | `n0_guarded_optional` | unit | M1 | `Z5.1c` | — |
| 05-03 | An unknown name or a type mismatch is refused with its path | `n0_unknown_or_type_path` | unit | M1 | `Z5.1c` | — |
| 05-04 | The N0 evaluator agrees with CPython on every accepted construct | `n0_cpython_differential` | unit | M1 | `Z5.1e` | — |
| 05-05 | N0 evaluation is bounded and cannot reach anything outside | `n0_evaluator_bounded_no_ambient_access` | unit | M1 | `Z5.1d` | — |
| 05-06 | Built-in InstinctFlow decision flows still compile | `instinct_builtin_flows_compile` | unit | M1 | `Z5.1e` | — |
| 05-07 | N1 has no network, file or environment access, and is deterministic beyond `now` | `n1_no_ambient_authority` | engine integration | M5 | `Z5.2a` | — |
| 05-08 | Each limit holds at its exact boundary and one unit over, and a breach fails only that step | `n1_step_limits_exact_and_over` | engine integration | M5 | `Z1.10` | — |
| 05-09 | A dead worker does not stop the engine or another run | `n1_worker_crash_isolated` | engine integration | M5 | `Z5.2b` | — |
| 05-10 | An invalid N1 result (wrong type, NaN) is refused and not checkpointed | `n1_invalid_result_no_checkpoint` | engine integration | M5 | `Z1.10` | — |
| 05-11 | Examples pin `now`; a failing example blocks the definition | `n1_examples_pin_now` | engine integration | M5 | `Z5.3` | — |
| 05-12 | A runtime upgrade re-runs examples before use | `n1_upgrade_revalidates_all` | engine integration | M5 | `Z5.3` | — |
| 05-13 | Owner edits pass the same validation | `owner_n1_edit_uses_validation` | API | M6 | `Z10.11b` | — |

## Reuse and retirement

Reuse InstinctFlow's limits/diagnostic pattern, not its expression semantics. No direct N0/N1 counterpart exists
in the invoice POC; its edit replay fixtures are carried to M6 `Z3.7`, not reinterpreted as proof of N1. The old
invoice-only code retires under `Z9.8` only after §7.4 safety tests are sorted and passing. Existing built-in
flow tests are carried/retained under 05-06.

## Handoffs and parallel work

`Z3.1` supplies schemas, `Z3.2` consumes checker and growing feature support; `Z1.10` integrates N1 and owns
05-08/10, `Z10.11` owns 05-13. `Z9.3` supplies scaffold and `V.2` test affordances; N1 can develop beside M1
after scaffold, closing only in M5. The integrator registers each module and pinned dependency in order.
