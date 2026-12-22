# Technical specification 5: code levels N0 and N1

Status: **in service**. Written 2026-12-03 as a design; checked against the code of release 0.11.0 on
2026-12-22. Section 1 (N0) is close to the code; for N1, [ADR 0021](../../adr/0021-n1-worker-monty-supervised-process.md)
and [ADR 0022](../../adr/0022-transform-step.md) are the references. Product specification: [assistant-engine.md](../assistant-engine.md) (section 2.2).
Definitions: [zoom 3](03-definitions.md). The language and runtime choices were confirmed by the trial of
section 6 on 2026-12-08.

| Level | Used for | Example |
| --- | --- | --- |
| **N0** expression | conditions, filters, small computed values in steps | `fields.amount_cents is not None and fields.amount_cents > 10000` |
| **N1** code | data shaping: format, (de)serialize, adapt, combine | turn `"12 janv. 2027"` into `"2027-01-12"`; merge a decision answer with extracted fields |

## 1. N0: a typed Python expression subset

Chosen by the pilot (the owner left it open, 2026-12-03): one syntax for N0 and N1, the one models
write best, made safe by a typed subset the engine checks fully before any card.

**As built.** In service ([ADR 0019](../../adr/0019-n0-hand-written-subset-parser.md)). Three additions or
differences: `is_set(x)` says whether an optional value is there; a list of literals is allowed to the right
of `in`; the `dates` functions always read Europe/Paris, whatever the owner's time zone
([ADR 0038](../../adr/0038-time-zones.md)).

### 1.1 Python is the contract

**What an expression computes is what CPython computes** (owner, 2026-12-03). The engine's own
evaluator must agree with CPython on every accepted construct; a **differential test** runs the same
expressions and inputs through both. A construct whose result cannot be guaranteed identical is
refused at validation rather than approximated. Examples of known divergences to handle or refuse:
`round(2.5)` (2 in Python), `-7 // 2` (−4), `7 / 2` (3.5), `len("Société")` (7 characters).

### 1.2 Allowed

- literals (string, integer, boolean, `None`), names of visible results and their fields with dot
  access, **bracket access for keys that are Python keywords or not identifiers**
  (`mail["from"]`), indexing of lists (`match.tasks[0]`);
- comparisons on same-type operands, `is None` / `is not None`, `in` on lists and strings;
- `and`, `or`, `not` **on booleans only**;
- arithmetic on numbers; conditional expression `a if cond else b`;
- `any(...)` / `all(...)` with a single generator over one list and one condition
  (`any(t.paid for t in tasks)`);
- functions and methods as in Python: `len`, `abs`, `round`, `str`, `int`, `s.lower()`,
  `s.upper()`, `s.startswith(...)`, `s.endswith(...)`;
- `now` (the trigger time, section 3) and a small **`dates` module** provided by the engine for what
  Python has no expression for: `dates.day(x)`, `dates.days_between(a, b)`, `dates.weekday(x)`,
  `dates.hour(x)`, all in the configured time zone (Europe/Paris by default), so "due today" means
  the local calendar day. The module has a Python reference implementation, used by the
  differential test and available to N1.

### 1.3 Refused

- statements, assignments, lambdas, comprehensions other than the single-generator `any`/`all`,
  imports, calls outside the list above;
- **non-boolean operands of `and` / `or` / `not`**: `fields.supplier or "unknown"` returns a string
  in Python and replaces valid empty values; write a conditional expression instead;
- comparisons between different types (`"5" > 3`), booleans used as numbers;
- chained comparisons mixing `in` or `is` with other operators;
- **unguarded reads of optional or nullable fields**: `fields.amount_cents > 10000` is refused when
  `amount_cents` may be absent; it must be guarded (`fields.amount_cents is not None and ...`). The
  checker tracks the guard on the right of `and` and inside `if`.
- expressions over the size limits (bytes, tokens, nesting depth, reused from InstinctFlow's
  expression limits), and constant arithmetic that can explode (`10 ** 10 ** 10`, `"a" * 10**9`).

### 1.4 Runtime errors

**As built.** The run ends at the step: there is no failure branch. A subscription has no condition; a
workflow starts with an `if` step instead. `find_tasks` matches exact pairs, not an N0 condition
([ADR 0028](../../adr/0028-waiting-tasks-across-runs.md)).

An error during evaluation (indexing an empty list, division by zero) fails the **step**, which
takes its failure branch (zoom 1). A subscription condition is evaluated as the **first step of the
run**, not during admission, so admission never fails on an expression. The condition belongs to
the subscription for the exact [event kind version](07-inputs-and-apis.md#2-event-kinds).

`find_tasks` conditions are evaluated by the engine per candidate task, after a database prefilter
on the indexed waiting keys and category; Python semantics apply, not SQL's.

### 1.5 Two expression languages, on purpose

InstinctFlow's decision flows keep their own expression language, unchanged (its syntax already
differs: `&&`, `!`, `is_set`, lowercase `true`, `//` as a comment). N0 is a separate module that
reuses its limits and diagnostic format. A check verifies that the built-in decision flows still
compile.

## 2. N1 runtime

**As built.** Monty 1.7.0, one new worker process per program, and no pool. The limits are applied by the
interpreter, by the process (`setrlimit`) and by the parent, which kills the worker. A definition may
raise them up to 10 s, 256 MB and 8 MB. The clock is absent, not frozen. A limit reached ends the run at
the step. The CPython fallback is not built, and there is no system sandbox.

**Lead: Monty** (Pydantic's interpreter for a Python subset, written in Rust), run **in a pool of
supervised worker processes**, never inside the engine process: an interpreter abort must not take
the engine down, and Monty's own documentation separates the in-process library from its
worker-process pool. The worker binary is pinned and shipped with the release.

| Limit | Enforcement |
| --- | --- |
| 1 s of computation | Monty's limit, plus a wall-clock deadline after which the engine kills the worker (an uninterruptible regex search included); the session is then discarded |
| 64 MB of memory | Monty's allocator limit, plus a process memory limit on the worker (cgroup or rlimit), since the allocator count is not the real process memory |
| 1 MB of output | enforced by the engine on the serialized result, prints and diagnostics, before buffering |
| determinism | Monty's clock frozen to `now`, randomness disabled, through its OS policy |

A limit breach fails the step, without retry, and takes its failure branch; it is distinct from the
run running out of its execution allowance (zoom 1).

**Fallback**: CPython in a confined subprocess (no network, no files), same entry point and limits.
Failed code is never retried automatically on the other runtime. The two runtimes differ (Monty's
`re` is a different regex engine), so the trial runs the same fixtures on both.

## 3. What N1 code can see and do

**As built.** There is no `transform(input, now)` function. A program reads the variable `source`, which holds
the declared arguments, and its last expression is the result. `now` is not given: pass it as an argument.
The engine's `dates` module is not available in N1. The result may hold lists and objects, three levels
deep at most.

- **One entry point on both runtimes**: `def transform(input, now)` returning a JSON value.
- **A pure transformation**: the result is validated against the step's declared schema, strictly
  (`12.0` for an integer, `NaN` or infinity are refused); no checkpoint is written for an invalid
  result.
- No tool, no host function, no outside call; anything needing a tool is a workflow step.
- A small standard library: `json`, `re`, `datetime`, `math`, and the engine's `dates` module.
- **`now`** is the triggering event's time, fixed for the whole run. **No elapsed time or deadline
  is exposed** (owner, 2026-12-03): code that branched on real time would compute differently in a
  simulation or after a restart.
- The run history records, for every N1 execution, its real start and end time and duration (the
  owner's request to keep duration and end time).

## 4. Where the code lives, how it is tested and edited

**As built.** The program is inside the definition, covered by the hash and shown on the card. It carries
**no examples**: the test cases of a proposal cover the workflow with canned transform results (zoom 3,
section 7). It is not run again before a new runtime is used, and the page does not edit it.

- **Inside the definition**, as text: covered by the hash, shown on the card (zoom 3).
- Every N1 step carries **examples**: input, `now`, expected output. Values are stored as embedded
  JSON text, so the definition's no-non-integer rule does not apply to them. Validation runs them in
  the worker pool before any card; one failing example blocks the definition.
- The runtime version is recorded with each validation; **a runtime upgrade re-runs every active
  definition's examples** and reports failures before the new runtime is used.
- **The owner can edit the code** in the web app: an editor with the step's schemas, examples run
  live in the worker pool, then the normal validation and activation (zoom 3).

```mermaid
flowchart LR
    write["Coordinator or owner<br/>writes N0 / N1"] --> parse["Parse<br/>(subset only)"]
    parse --> types["Check names, types,<br/>guards against schemas"]
    types --> ex["Run N1 examples<br/>in the worker pool"]
    ex -- "all pass" --> card["Version + card"]
    parse -- refused --> err["Errors with path<br/>back to the author"]
    types -- mismatch --> err
    ex -- "example fails" --> err
```

## 5. Parser and checker

**As built.** A hand-written parser, checker and evaluator in `assistant-core`, without any new dependency
([ADR 0019](../../adr/0019-n0-hand-written-subset-parser.md)).

No maintained Python parser crate is in the workspace today (Ruff's parser is an internal
component; RustPython's parser has had no release since 2024). The trial first tries **Monty's own
parser and its bundled type checker**, fed with type stubs generated from the declared schemas,
before writing a checker.

## 6. Trial before the choice is recorded

**Historical.** The trial ran on 2026-12-08 and passed: 30 of 30 conditions and 15 of 15 transforms.

Throwaway, outside the repository, on the target host:

1. **Oracle first**: realistic conditions and transforms from the target domains (invoices,
   calendar, newsletters, homelab) are specified with their expected results **before** any code is
   generated. 30 conditions, 15 transforms, plus a few written by the owner.
2. The coordinator's model writes them in the Python subset, and **the same 30 conditions in CEL**.
3. Measured: correct at first attempt; correct after one round of validation errors; errors caught
   by the checker versus seen only at run time; false accepts and false rejects; Monty coverage of
   the transforms; parity of the 15 transforms on the CPython fallback; differential test of the
   N0 evaluator against CPython; limit enforcement (infinite loop, memory growth, huge output,
   catastrophic regex); cold and warm call latency; crash isolation (kill a worker while another
   run progresses); effort to build the checker.
4. **Pass thresholds** fixed before the trial: at least 27 of 30 conditions correct after one
   correction round, at least 13 of 15 transforms running on Monty, no false accept, every limit
   enforced. A checker effort beyond a budget fixed before the trial switches N0 to CEL.
5. Results and their evidence (model and prompts, pinned versions, fixtures) are recorded with the
   ADR.

## 7. Checks

This is what the design wanted proven, not a list of existing tests. The rows on examples, runtime
upgrades and owner edits have no code to test.

| Contract | Proof |
| --- | --- |
| Constructs outside the subset are refused at validation | one refused example per construct of 1.3 |
| Unguarded reads of optional fields are refused; guarded ones accepted | schema with optional fields |
| An unknown name or a type mismatch is refused with its path | wrong field, string vs integer |
| The N0 evaluator agrees with CPython on every accepted construct | differential test over generated expressions |
| N0 evaluation is bounded and cannot reach anything outside | size-limit and explosion cases |
| Built-in InstinctFlow decision flows still compile | existing flows test |
| N1 has no network, file or environment access, and is deterministic beyond `now` | code trying each; `random`, `time.time()` |
| Each limit holds at its exact boundary and one unit over, and a breach fails only that step | per-limit tests, node override within the global ceiling |
| A dead worker does not stop the engine or another run | kill a worker mid-run |
| An invalid N1 result (wrong type, NaN) is refused and not checkpointed | transform returning `12.0` for an integer, `NaN` |
| Examples pin `now`; a failing example blocks the definition | wrong expected output |
| A runtime upgrade re-runs examples before use | version bump test |
| Owner edits pass the same validation | invalid edit in the web editor |
