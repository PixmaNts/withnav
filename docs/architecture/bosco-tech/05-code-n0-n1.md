# Technical specification 5: code levels N0 and N1

Status: **in service**. Product specification: [bosco-engine.md](../bosco-engine.md) (section 2.2).
Decisions: [ADR 0019](../../adr/0019-n0-hand-written-subset-parser.md) (N0),
[ADR 0021](../../adr/0021-n1-worker-monty-supervised-process.md) and
[ADR 0022](../../adr/0022-transform-step.md) (N1).

| Level | Used for | Example |
| --- | --- | --- |
| **N0** expression | conditions and small computed values in steps | `fields.amount_cents is not None and fields.amount_cents > 10000` |
| **N1** program | data shaping: format, (de)serialize, adapt, combine | turn `"12 janv. 2027"` into `"2027-01-12"` |

## 1. N0: a typed Python expression subset

One syntax serves N0 and N1, the one models write best. A typed subset, checked fully before any proposal, makes
it safe.

### 1.1 Python is the contract

**What an expression computes is what CPython computes** (owner, 2026-12-03). A differential test compares the
evaluator with recorded CPython results. A construct whose result cannot be guaranteed identical is refused
rather than approximated. Known traps: `round(2.5)` is 2 in Python, `-7 // 2` is −4, `7 / 2` is 3.5, and
`len("Société")` is 7.

### 1.2 Allowed

- literals (string, integer, boolean, `None`), names of visible results and their fields with dot access,
  bracket access for keys that are Python keywords or not identifiers (`mail["from"]`), indexing of lists. A field is always the data's, never a Python method: `fields.items` reads
  the field named `items`;
- comparisons on same-type operands, `is None` / `is not None`, `in` on lists and strings, and a non-empty
  list of literals to the right of `in` (`fields.currency in ["EUR", "CHF"]`);
- `and`, `or`, `not` **on booleans only**;
- arithmetic on numbers; the conditional expression `a if cond else b`;
- `any(...)` / `all(...)` with one generator over one list and one condition;
- `is_set(x)`, `len`, `abs`, `round`, `str`, `int`, `s.lower()`, `s.upper()`, `s.startswith(...)`,
  `s.endswith(...)`;
- `now`, the time of the event, and the **`dates` module**: `dates.day(x)`, `dates.days_between(a, b)`,
  `dates.weekday(x)`, `dates.hour(x)`. They read the approved cron schedule's zone, or the owner's
  current zone without cron. A waiting run without cron uses the new setting on resumption
  ([ADR 0038](../../adr/0038-time-zones.md)).

### 1.3 Refused

- statements, assignments, lambdas, other comprehensions, imports, and calls outside the list above;
- **non-boolean operands of `and` / `or` / `not`**: `fields.supplier or "unknown"` returns a string in Python
  and replaces valid empty values; write a conditional expression;
- comparisons between different types (`"5" > 3`), booleans used as numbers;
- chained comparisons mixing `in` or `is` with other operators;
- **unguarded reads of optional fields**: `fields.amount_cents > 10000` is refused when `amount_cents` may be
  absent. Guard it: `fields.amount_cents is not None and ...`;
- expressions over the size limits (4,096 bytes, 128 tokens, 16 levels of brackets), and every power (`**`).

### 1.4 Runtime errors

An error during evaluation (an empty list indexed, a division by zero) fails the step, which ends the run.

### 1.5 Two expression languages, on purpose

InstinctFlow's decision flows keep their own expression language, whose syntax differs (`&&`, `!`, `//` as a
comment). N0 is a separate module that copies its limits.

## 2. N1 runtime

**Monty**, Pydantic's interpreter for a Python subset, pinned and shipped with the release as
`bosco-n1-worker`. Each program runs in **a new process**, never inside the engine: an interpreter that
aborts must not take the engine down.

| Limit | Default | Ceiling | Enforced by |
| --- | --- | --- | --- |
| Computation | 1 s | 10 s | the interpreter, the process's CPU limit, and a deadline after which the host kills it |
| Memory | 64 MB | 256 MB | the interpreter's allocator and the process's address space. The usable heap is smaller than the figure |
| Output | 1 MB | 8 MB | the host, counted while it reads: Monty has no such limit |

A limit reached ends the run at the step, without retry. The confinement is the language's and these limits,
**not a system sandbox**. Confined CPython is not a fallback: it has full access to the host unless the
operating system removes it, so it would need the launcher of N2 first ([the engine specification](../bosco-engine.md#8-n2-extensions)).

## 3. What a program sees and does

- It reads the variable `source`, which holds the declared arguments. Its last expression is the result.
- The result is checked strictly against the declared fields (`12.0` for an integer is refused), and only
  those fields are kept. They may be lists and objects, three levels deep at most.
- It has no tool, network, file, environment, clock or unseeded randomness: the same input gives the same
  result, live or replayed. Pass `now` as an argument when it is needed.

## 4. Where the code lives

Inside the definition, as text: covered by the hash and shown in full on the proposal. A syntax error shows at
run time, since the program is parsed by the worker only.
