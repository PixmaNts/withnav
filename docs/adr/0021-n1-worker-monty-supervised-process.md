# The N1 worker runs Monty in a supervised process, and its limits are enforced by the OS

Date: 2026-12-14

Status: Accepted. Specification: [05-code-n0-n1.md](../architecture/bosco-tech/05-code-n0-n1.md)
§§2, 3. Its last point, « Not wired to workflows », is superseded by
[0022](0022-transform-step.md). Related:
[0019](0019-n0-hand-written-subset-parser.md) (the N0 parser, whose confines end where N1 begins).
Implemented in `crates/bosco-n1-worker/` on branch `feat/workflow-close-task`.

## Context

`crates/bosco-n1-worker/` was a stub that printed "not implemented" and exited.
The engine has no N1 step type, and the specification's N1 runtime section has
been a proposal since 2026-12-03: Monty in a supervised worker process, one second
of computation, 64 MB of memory, 1 MB of output, limits enforced by the OS.

Two things had to be settled before a workflow could ever depend on it.

The first is what the sandbox actually is. Monty's own security page says the
isolation is language-level, not an OS boundary, and Monty's own defaults are a
*hosted* sandbox: the clock reads the process clock, and an unseeded `random`
draws OS entropy. A host that assumes absence because it did not ask for access
would be wrong by default. A transform must also compute the same bytes on a
replay as it did live, which the process clock defeats.

The second is that the interpreter's budgets are not the process's limits.
Monty's execution-time budget advances at checkpoints in its VM and does not cover
its own initial compile; a single long-running compiled operation (a pathological
regex match) never reaches a checkpoint. Its memory limit counts allocations that
pass through the allocator it is given, not the process's address space. Neither
is a bound on a hostile program by itself.

## Decision

- **Runtime: Monty 1.7.0, pinned.** Published 2026-12 and declaring
  `rust-version = "1.98"`; the workspace floor was raised to 1.98 for it in
  `20379539` rather than splitting the crate's MSRV. The launch does not shell out
  to CPython: the fallback in the specification stays unimplemented until its own
  confinement is demonstrated.
  A throwaway trial of 2026-12-08 ran 15 transform programs of the kinds the product
  needs, and all 15 passed. Their expected results came from CPython; it did not test
  programs written by the owner, nor the output limit.
- **One task per process.** The binary reads one JSON task on stdin, writes one
  JSON reply on stdout, exits. No state, no module cache, no pool, no reuse. The
  protocol is `{"source", "program", "limits"}` in and
  `{"ok": true, "result"}` / `{"ok": false, "error": {"code", "message"}}` out,
  with `invalid_task`, `sandbox_error`, `time_limit`, `memory_limit`,
  `output_limit` and `worker_crashed` as the whole vocabulary. A task
  outcome exits zero; only a failure of the worker itself exits non-zero (70).
- **Capabilities are configured away, then proven absent.** The run sets an
  explicit `OsPolicy` — `datetime: CallHost`, `sleep: CallHost`,
  `process_time: Zero`, `random_start: CallHost`, UTC zone — and installs no host,
  so the clock, sleeps and unseeded entropy raise `NotImplementedError` inside the
  sandbox. No mount table is installed, so `open()` has nothing to reach. Each of
  those attempts is a test that must be refused, and one test pins the module list
  to `monty::builtin_module_names()` so an upgrade cannot widen the surface
  silently.
- **Limits are OS limits, applied by the child before it runs anything.** The
  worker calls `setrlimit` itself: `RLIMIT_CPU` at the whole second the
  millisecond budget rounds up to, `RLIMIT_AS` at exactly the memory budget,
  `RLIMIT_FSIZE` as a write backstop, `RLIMIT_CORE` to zero. It arms
  `monty-alloc`'s hard ceiling with `OOM_EXIT_CODE` above Monty's soft
  `max_memory`, so an allocation refusal below the interpreter is still reported
  as a memory breach rather than as an abort indistinguishable from a crash. A
  limit that cannot be installed makes the worker exit non-zero instead of
  running unbounded.
- **The parent owns the two bounds a child cannot give itself.** A wall deadline
  of `cpu_ms + 3 s`, covering process start, Monty's parse and compile, and the
  reply; and a reply ceiling counted *while reading* stdout, because `RLIMIT_FSIZE`
  does not apply to a pipe. Past either, the parent kills the child and reports
  `time_limit` or `output_limit`. Every path calls `wait`, so no killed child is
  left unreaped.
- **Not wired to workflows.** No new step type, no schema, no migration. The
  engine and the workflow card are the next tranche, after a review of this bench.

## Consequences

- A worker that loops, crashes, or floods stdout no longer decides anything about
  its caller: the parent survives all three, and a run that breached a limit does
  not affect the next one.
- The promised limits are now observable facts rather than declarations: a
  one-second loop ends in `time_limit`, a 100-million-element list ends in
  `memory_limit`, a 2 MB reply ends in `output_limit`, and the same task produces
  the same reply bytes twice.
- The confinement is language-level plus rlimits. **There is no OS isolation** —
  no namespaces, cgroups or seccomp — and the README says so in those words. A bug
  in Monty's interpreter or in the capability policy above is a bug in the
  confinement. Whether a first delivery needs a namespace or a cgroup on top is
  left open, with the bench as the baseline to compare against.
- `RLIMIT_AS` counts address space, not live heap: the usable Python heap is the
  budget minus the worker's own footprint, which was not measured. The README
  states that the 64 MB is not 64 MB of data.
- Boundary exactness is not claimed: the bench proves small workloads succeed and
  five-fold overshoots die, not the byte either side of a limit. Nor is the layer
  proven for every breach: the endless loop was stopped by Monty's own budget at
  1.003 s, before the parent's deadline, and `RLIMIT_CPU` was not independently
  provoked; the parent's kill is proven separately on a child that never answers.
- A Monty upgrade must re-run `cargo test -p bosco-n1-worker` before it is
  used: the module-list test, the capability tests and the determinism test are
  the gates that would catch a changed subset or a changed default.
- The fallback to confined CPython stays unimplemented, and a runtime that is
  absent, incompatible or unable to establish its limits means N1 is unavailable
  in the product — never a silent in-process or CPython substitute.

## Notes

2026-12-30. A calculation and a function of an app now go through the same process and the same
messages: `Supervisor` and the `{"source", "program", "limits"}` document are gone, and
`call::converse` starts, bounds and reaps the process. The codes and the limits above are unchanged. The
current contract is in the [crate's README](../../crates/bosco-n1-worker/README.md).
