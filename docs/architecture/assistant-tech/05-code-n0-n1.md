# Technical specification 5: code levels N0 and N1

Status: **Proposed**, 2026-12-03. Product specification: [assistant-engine.md](../assistant-engine.md)
(section 2.2). Definitions: [zoom 3](03-definitions.md). Settled with the owner in the technical
grill of 2026-12-03; the language and runtime choices are confirmed by the trial in section 5
before an ADR is written.

| Level | Used for | Example |
| --- | --- | --- |
| **N0** expression | conditions, filters, small computed values in steps | `fields.amount_cents > 10000 and fields.supplier == "EDF"` |
| **N1** code | data shaping: format, (de)serialize, adapt, combine | turn `"12 janv. 2027"` into `"2027-01-12"`; merge a decision answer with extracted fields |

## 1. N0 language: a checked Python expression subset

The owner left this choice to the pilot (2026-12-03). Requirements: written by a model, checked
before any card (references and types, zoom 3), no outside access, always terminates.

**Choice (to confirm by the trial):** N0 expressions are **Python expressions restricted to a small
subset**, parsed by the engine and **type-checked against the declared schemas** before activation:

- allowed: literals, names of earlier results and their fields (`fields.reference`), indexing
  (`match.tasks[0]`), comparisons, `and` / `or` / `not`, arithmetic, `in`, conditional expression,
  a fixed set of functions (`len`, `lower`, `upper`, `startswith`, `contains`, `round`, `date`,
  `days_between`);
- refused: statements, assignments, lambdas, comprehensions, imports, attribute calls outside the
  fixed set, anything with side effects.

The engine walks the parsed expression, resolves every name against the step's visible scope and
its declared types, and rejects type mismatches. The model writes one syntax for N0 and N1 (the
language it writes best), and the "untyped Python" concern is handled by the engine's checker on a
subset small enough to type fully.

Why not the alternatives:

- **Extending InstinctFlow's expression language**: today it accepts plain names only, no paths,
  lists or most functions; extending it means building a language.
- **CEL** (Google's typed expression language): designed for exactly this, but a third syntax for
  the model, and the Rust implementation passes about 75 % of the conformance tests. It stays the
  fallback if the trial shows the checker is too costly to build.

## 2. N1 runtime

**Lead: Monty** (Pydantic's interpreter for a Python subset, written in Rust). Adoption criteria,
measured by the trial:

1. it runs the data-shaping code the coordinator writes (dates in French, JSON reshaping, regular
   expressions);
2. no network, file or environment access is reachable from the code;
3. limits hold: 1 s of computation, 64 MB of memory, 1 MB of output (product spec 2.2);
4. a crash or an infinite loop in the code does not take the engine down (in-process with hard
   limits, or Monty's worker-process pool).

**Fallback**: CPython in a subprocess with no network and no files.

## 3. What N1 code can see and do

- **A pure transformation**: input JSON in, output JSON out, validated against the step's declared
  schema.
- No tool, no host function, no outside call. Anything needing a tool is a workflow step.
- A small standard library: `json`, `re`, dates, `math`.
- **No randomness.** The engine provides **`now`**: the triggering event's time, fixed for the
  whole run, so a simulation computes the same result as the real run. The code also receives the
  run's **elapsed execution time and its deadline** (when its allowance ends), read-only.
- The engine records, for every N1 execution, its real start and end time and duration in the run
  history.

## 4. Where the code lives, how it is tested and edited

- **Inside the definition**, as text: covered by the hash, shown on the card (zoom 3).
- Every N1 step carries **examples**: input → expected output, e.g. `"12 janv. 2027"` →
  `"2027-01-12"`. Validation runs them before any card; one failing example blocks the definition.
- **The owner can edit the code** in the web app (owner, 2026-12-03): a code editor with the
  step's input and output schemas, its examples run live, then the normal validation and activation
  (zoom 3, section 5).

```mermaid
flowchart LR
    write["Coordinator or owner<br/>writes N0 / N1"] --> parse["Parse<br/>(subset only)"]
    parse --> types["Check names and types<br/>against declared schemas"]
    types --> ex["Run N1 examples<br/>in the sandbox"]
    ex -- "all pass" --> card["Version + card"]
    parse -- refused --> err["Errors with path<br/>back to the author"]
    types -- mismatch --> err
    ex -- "example fails" --> err
```

## 5. Trial before the choice is recorded

A throwaway trial, outside the repository:

1. The coordinator's model writes **30 realistic conditions** and **15 realistic transforms** from
   the target domains (invoices, calendar, newsletters, homelab), in the Python subset; a sample
   of the conditions also in CEL for comparison.
2. Measured: correct at first attempt; errors caught by the checker before running; errors only seen
   at run time; Monty coverage of the transforms; limit enforcement (infinite loop, memory bomb,
   huge output); startup time per call; crash isolation.
3. Outcome recorded in an ADR: N0 syntax and checker, N1 runtime.

## 6. Checks

| Contract | Proof |
| --- | --- |
| Constructs outside the subset are refused at validation | one refused example per construct |
| An unknown name or a type mismatch is refused with its path | wrong field, string vs integer |
| N0 evaluation always terminates and cannot reach anything outside | fuzzed expressions |
| N1 has no network, file or environment access | code trying each |
| N1 limits hold and a breach fails only that step | infinite loop, memory growth, 10 MB output |
| A crash in N1 code does not stop the engine | crashing transform during a run |
| `now` is the trigger time in real runs and simulations alike | same transform, run and simulated |
| A failing example blocks the definition | wrong expected output |
| Owner edits pass the same validation | invalid edit in the web editor |
