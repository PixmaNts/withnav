# The transform step runs N1 in a supervised worker reached through a host port

Date: 2026-12-15

Status: Accepted. Specification: [05-code-n0-n1.md](../architecture/bosco-tech/05-code-n0-n1.md)
§§2, 3. Related: [0021](0021-n1-worker-monty-supervised-process.md) (the worker and its
supervisor, which this decision wires). Implemented on `feat/transform-card` across
`bosco-core`, `bosco-engine`, `bosco` and `bosco-n1-worker`.

## Context

`crates/bosco-n1-worker` had proven, against a real child process, that one Monty program can
run under OS limits with the clock and unseeded entropy configured away, and that a loop, a crash
or a flooded pipe is killed and reaped without reaching the caller. But it was a bench: no
workflow step existed, no schema admitted one, and nothing in the engine or the host called the
worker. The engine had to be wired to it without ever loading Monty into its own process, and
without a fallback that would run arbitrary workflow text in-process.

## Decision

- **One step shape, closed.** A `transform` step holds `program` (never parsed at validation; the
  worker parses it at execution), `arguments` (N0 expressions of any serializable value, projected
  into the worker's `source`; dates and datetimes are passed as ISO-8601 text), `result` (a
  non-empty closed set of primitive fields later steps read under the step's id), and optional
  `limits` (`cpu_ms`, `memory_bytes`, `output_bytes`). The schema is `additionalProperties: false`
  throughout; the validator bounds program bytes, argument count and names, result fields and the
  limit ceilings with the same constants the worker refuses.
- **A host port, not a dependency.** The engine talks to a `TransformRunner` trait
  (`crates/bosco-engine/src/ports/transform.rs`); `bosco-n1-worker` is a dependency of the
  `bosco` host crate alone, which implements the port with `HostTransform` over the worker's
  `Supervisor`. Monty never runs in the engine's process, and there is no in-process interpreter
  for the no-worker case. The engine calls `run` from `tokio::task::spawn_blocking`, because the
  supervisor spawns, blocks on and kills a child process.
- **Refused at proposal, not at run, when the worker is absent.** A workflow with a `transform`
  step at any depth requires a configured runner whose `available()` is `Ok(())` at proposal and
  again at approval, with a stable `transform_unavailable` diagnostic naming the step and the
  reason (the binary path is local configuration, never secret). The same code is what a missing
  runner or a worker `Unavailable` reply produces at run time.
- **One run, one bounded worker.** The engine builds `source` from the arguments, sends `program`
  and the limits, and the supervisor runs exactly one process. There is no retry and no fallback.
  A failed worker, a breached limit, a crashed run, or a result outside `result` ends the run at
  the step through the existing `finish_with_code` path, so the failing node appears in `run.path`
  with its stable code in `failure` — `transform_invalid_task`, `transform_error`,
  `transform_time_limit`, `transform_memory_limit`, `transform_output_limit`,
  `transform_worker_crashed`, `transform_unavailable`, `transform_result_invalid`. Only a stable
  identifier reaches `failure`: the worker's message stays in logs.
- **Strict validation before any checkpoint.** A worker's result is outside data, so it is checked
  exactly like a tool's structured answer before it is committed: an object, every declared field
  present and decoded with the strict `value::Value::from_json` (a fractional number for an
  integer is refused), and only the declared fields kept. An invalid result is
  `transform_result_invalid`, committed nowhere.
- **Resume without recomputation.** The checked result is committed as the step's `node_result`
  and read back by the next drain through the ordinary `Reading::record`; a process stopped before
  the step re-runs it (pure, no outside effect), a process stopped after it resumes at the next
  step and never calls the worker again.
- **The run's allowance and claim fence are the existing machinery.** The transform's wall time is
  spent inside the run's allowance; `TimedOut` and claim renewal stay with the checkpoint and
  `pinned_at` paths already in place.

## Consequences

- A workflow can now transform an event or earlier results in a supervised Monty process and turn
  the declared scalar fields into decisions, tasks or outputs, with each failure visible in the run
  path and no partial checkpoints on the way.
- The confinement remains language-level plus `setrlimit`: no OS namespaces, no seccomp, Linux
  only (the worker refuses to run where `setrlimit` is unavailable). A bug in Monty or in the
  capability policy is a bug in the confinement; this is stated in the worker's README and remains
  true where the step is wired.
- The program is not parsed at validation, so a syntax error is a run failure (`transform_error`),
  never a proposal diagnostic. The program's full text is in the proposal and in the inspector.
- The worker binary must be shipped next to the `bosco` executable; `HostTransform::next_to_exe`
  resolves it there, and a missing binary makes every `transform` proposal fail before anything is
  stored, never partially.
- The bench's exactness claims are inherited: boundary precision, the usable heap under a 64 MiB
  `RLIMIT_AS`, and float formatting stability across Monty versions are the worker's open limits.
- `bosco-n1-worker` remains the worker and supervisor; it is no longer "a bench": the host
  reaches it at run time through `TransformRunner`.

## Notes

2026-12-22. The fields of `result` may now be lists and objects too, nested three levels deep at most, and not
primitive values only. HTTP sources run their program in the same worker
([0032](0032-http-input-sources.md)). System isolation of the worker is still not built.

2026-12-30. `HostTransform` starts the worker with `call::converse`, as an app's functions do; the
separate `Supervisor` is gone.
