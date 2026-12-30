# bosco-n1-worker

One program, one process. The binary reads a call on stdin, runs its program in
[Monty](https://crates.io/crates/monty) 1.7.0 under real OS limits, and answers on stdout. The crate
also holds the host's side (`call::converse`): it starts the process, bounds how long it may run and
how many bytes it may answer, kills it on a breach, and always reaps it. There is no pool and no
in-process fallback.

Two kinds of program go through it, the same way:

| | A workflow's calculation (`Work::Transform`) | A function of an app (`Work::Function`) |
| --- | --- | --- |
| Called by | `crates/bosco/src/n1.rs`, the engine's `TransformRunner` port | `crates/bosco/src/apps/call.rs` |
| Is given | the name `source` | its arguments, and `sql`, `fetch`, `tool`, `send`, `now` |
| Gives | its last expression | what the function returns |
| `print()` | dropped | kept for the author, 16 KiB |
| Computing | 1 s, up to 10 s | 2 s, waits aside |
| CPU of the process | the computing, in whole seconds | four times the computing |
| Memory of the process | 64 MiB, up to 256 MiB | 256 MiB |
| Memory of the program | all of it | half of it: the rest is for reading what the host answers |
| Answer | 1 MiB, up to 8 MiB: the JSON result and 21 bytes around it | 4 MiB |
| Failure told | 1 KiB | 4 KiB |
| Request | 1 MiB, of which 64 KiB of program | 16 MiB |

`bosco-n1-worker probe` says which of files, sockets and programs this kernel refuses such a process.

## The contract

One JSON document per line, for `bosco-n1-worker transform` or `bosco-n1-worker call`:

```text
host    {"program": "<code>", "work": {"transform": {"source": <json>}}, "limits": {"cpu_ms": 1000, "memory_bytes": 67108864, "output_bytes": 1048576}}
host    {"program": "<code>", "work": {"function": {"name": "main", "args": {}, "now": "<RFC 3339>"}}, "limits": {…}}
process {"ask": {"name": "sql", "args": […], "named": {…}}}          a function of an app only
host    {"ok": <json>} or {"raise": "os", "message": "…"}
process {"done": {"value": <json>, "prints": "…"}}
process {"failed": {"why": {"code": "sandbox_error", "message": "ValueError: ..."}, "prints": "…"}}
```

Codes are stable: `invalid_task`, `sandbox_error`, `time_limit`, `memory_limit`, `output_limit`,
`worker_crashed`.

Exit status is zero for every outcome of a program, including one that raised: the answer already
says what happened. A non-zero exit (70) means the worker itself failed: it could not install a
limit, or the host was gone. The host reports that as `worker_crashed`, with what the process wrote on
stderr.

## The language is Monty's subset, not Python

This worker does not embed Python and never shells out to a CPython interpreter.
It runs **the subset Monty 1.7.0 supports**, parsed by Ruff's parser and executed
on Monty's own bytecode VM. Saying "it runs Python" would be false in both
directions: valid CPython that Monty does not implement is refused, and Monty's
behaviour (its `re` engine, its numeric edge cases, its missing features) is its
own.

What is importable inside the sandbox (Monty's builtin module list, asserted by
`tests/banc.rs`):

`annotationlib`, `asyncio`, `base64`, `binascii`, `bisect`, `collections`, `copy`,
`csv`, `dataclasses`, `datetime`, `decimal`, `fnmatch`, `functools`, `hashlib`,
`itertools`, `json`, `math`, `os`, `os.path`, `pathlib`, `posixpath`, `random`,
`re`, `statistics`, `sys`, `time`, `tomllib`, `typing`, `unicodedata`.

The presence of `os`, `time` and `random` does not mean their host-touching
functions work. That is the next section.

No third-party package is available, no `import` of a file, no module search path
outside those modules.

The data model crossing the boundary is JSON: `null`, booleans, numbers, strings,
arrays and string-keyed objects, nested at most 64 levels. Integers must fit in 64
bits. A result of any other type (`bytes`, `set`, a class instance, a `dict` with
non-string keys, `NaN`, infinity) is refused by name rather than stringified.

## Capabilities: absent by configuration, proven by tests

Monty's defaults are a *hosted* sandbox: the clock reads the process clock and an
unseeded `random` draws OS entropy. This worker configures an explicit
`OsPolicy` that routes each of those to a host, which refuses them all. The effect is
that they raise `NotImplementedError` inside the sandbox:

| Attempt | Result |
| --- | --- |
| `time.time()`, `time.monotonic()`, `datetime.now()`, `date.today()` | `NotImplementedError` |
| `time.process_time()` | returns a constant `0.0`, so it cannot witness elapsed time |
| `time.sleep()` | `NotImplementedError` |
| `random.random()` without a seed, `os.urandom()` | `NotImplementedError` |
| `random.seed(n)` then draws | works, and is deterministic |
| `open(...)` anywhere | `NotImplementedError` — no mount table is installed, so there is no filesystem to reach |
| `os.environ` | `NotImplementedError` |
| `import socket`, `import subprocess` | `ModuleNotFoundError` |
| `os.system` | `AttributeError` — the module carries no such name |

The tests do not assume this: each row above is a test that runs the attempt and
requires the refusal, and one test asserts that the module list above is exactly
`monty::builtin_module_names()`, so a Monty upgrade that adds a module fails the
bench instead of silently widening the surface.

## Limits: enforced, not declared

For a calculation with the default limits:

| Bound | How |
| --- | --- |
| 1 s of computation | Monty's `max_feed_duration` **and** `RLIMIT_CPU` (whole seconds, rounded up) **and** a parent wall deadline of `cpu_ms + 3 s` covering start, parse and compile |
| 64 MiB of memory | `RLIMIT_AS` at exactly the budget, Monty's `max_memory` soft limit, and `monty-alloc`'s hard ceiling above it with `OOM_EXIT_CODE` |
| 1 MiB of reply | counted by the parent **while reading** stdout; past the ceiling the child is killed and the reply is `output_limit` |
| 1 MiB of request | refused while reading stdin, before anything runs |
| 64 KiB of program | refused before parsing, because parsing and compiling happen outside Monty's checkpoint budget |

The worker applies `setrlimit` to itself *before* compiling or running the program,
and exits non-zero instead of running if a limit cannot be installed.

A breach never retries and never falls back. A killed worker is a coded failure, not a
panic: the parent survives a child that loops, a child that crashes and a child
that floods stdout, and every way out of `converse` kills and waits, so no
process is left behind (a test scans `/proc` for zombie children after the fact).

## What is **not** guaranteed

This is the honest half, and it matters more than the table above.

- **OS isolation only where the kernel offers it.** Before a program runs, the process denies itself
  files (Landlock) and every system call it does not need (seccomp), sockets and new programs included
  (`src/deny.rs`). On a kernel without them it goes on with what follows. There are no namespaces, no
  cgroups, no separate user. Confinement is language-level (Monty has no filesystem, socket,
  process or environment primitive available without a host that is not
  installed) plus process limits. A bug in Monty's interpreter, or in the
  capability policy above, is a bug in the confinement. Running one sandbox per
  OS namespace, or under a cgroup, remains an open decision.
- **`RLIMIT_AS` counts address space, not live heap.** Mapped text, thread stacks
  and the worker's own footprint all spend the 64 MiB. The usable Python heap is
  therefore *smaller* than 64 MiB; it is not 64 MiB of data. The exact
  footprint was not measured — what is proven is that a small task runs with the
  ceiling at 64 MiB and a 320 MB allocation inside it dies. The
  interpreter's own byte accounting is the finer-grained bound, and it only sees
  allocations that pass through the allocator.
- **Boundary exactness is not proven, and for one bound neither is the layer.**
  The bench proves "a small task works" and "a 5× overshoot dies", not the
  behaviour one byte either side of 1 s, 64 MiB or 1 MiB. For the endless loop the
  answer came from Monty's own budget at 1.003 s, before the parent's 4 s
  deadline, so neither the parent's kill nor `RLIMIT_CPU` was what stopped that
  run; the parent's kill is proven on a child that never answers (`sleep 20`), and
  `RLIMIT_CPU` was never independently provoked, because a program that computes
  without reaching a checkpoint is not in the bench. For the allocation breach the
  bench cannot say whether Monty's soft limit raised `MemoryError` or the
  allocator ended the process with `OOM_EXIT_CODE`; both are reported as
  `memory_limit`.
- **The output ceiling bounds the reply, not the memory a program may spend
  building it.** A program that builds 60 MiB of data and returns a small slice
  of it is within limits.
- **Determinism is limited to the absence of clock and entropy, plus a JSON
  serializer with sorted keys.** Two runs of the same task produced identical
  bytes on this host. Not proven: stability across Monty versions (an upgrade
  must re-run the bench), float formatting outside the tested range, and anything
  about `hash()`-ordered output — which is why returning a `set` is refused.
- **Linux only.** `setrlimit` is the enforcement; on a platform without it the
  worker refuses to run rather than run unbounded. The release ships Linux
  binaries.
- **The worker's own failure path is implemented, not exercised.** It exits 70
  when it cannot install a limit or write its reply, and the parent then reports
  `worker_crashed`; the bench proves the parent's side with a child that exits
  non-zero, but no call it can build makes `setrlimit` fail.
- **No authentication, no audit.** The request is trusted input from the parent.
  Error messages can quote the program's own text and exception text, bounded to
  1 KiB for a calculation and 4 KiB for an app; they are not guaranteed free of data the program held.
- **No pool.** One program per process, no reuse, no warm
  pool, no scheduling. Process start plus Monty's parse/compile is paid on every
  run.

## Running the bench

```sh
cargo test -p bosco-n1-worker
```

The integration tests (`tests/banc.rs` for a calculation, `tests/call.rs` for a function of an app
and the host's side) spawn the real binary
(`env!("CARGO_BIN_EXE_bosco-n1-worker")`) and take a few seconds: one test
burns a full second of CPU, and the parent's kill tests wait for a deadline.

## Version

Monty 1.7.0, pinned exactly, with a Rust floor of 1.98 (Monty's own
`rust-version`). See `docs/adr/0021-n1-worker-monty-supervised-process.md`.
