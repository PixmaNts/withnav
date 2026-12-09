# N0 expressions are parsed by a hand-written subset parser in `assistant-core`

Date: 2026-12-09

Status: Proposed. Specification: [05-code-n0-n1.md](../architecture/assistant-tech/05-code-n0-n1.md)
§§1, 5, 6. Implemented in `crates/assistant-core/src/n0/` by commit `0d93fd04` on branch
`assistant/n0`. That commit was written before this record and is kept unchanged.

## Context

The assistant engine has two code levels:

- **N0**, a typed subset of Python expressions, used for conditions, filters and small computed
  values.
- **N1**, small Python transformations, run by the Monty interpreter in separate worker processes.

N0's contract has two parts:

- An accepted expression computes what CPython computes.
- Anything outside the subset is refused at validation, with a code and a location the author can
  act on.

The parser is the first stage. Type, schema and guard checks and the evaluator build on its tree.

Constraints on the choice:

- `assistant-core` holds pure rules. It must not depend on the N1 runtime or on a Python
  installation.
- The subset is small: literals, names, field and bracket access, list indexing, comparisons,
  `and`/`or`/`not`, arithmetic, the conditional expression, and a fixed list of calls, including a
  single-generator `any`/`all`.
- Every construct outside the subset needs its own refusal.
- Input size must be bounded before any work is done.
- The workspace declares `rust-version = "1.89"`. The N1 worker is not built in this workspace.

Specification §5 asked to try Monty's own parser and type checker first. The 2026-12-08 N0/N1
trial did not measure either: its checker was throwaway Python built on CPython's `ast` module.

## Decision

- **A hand-written lexer and recursive-descent parser** in `assistant-core::n0::syntax`.
  - It accepts only the subset grammar and produces a subset tree whose nodes carry byte spans.
  - Constructs outside the subset are refused with stable `n0.*` codes, defined in
    `assistant-core::n0::diagnostics`.
  - It adds no dependency.
- **The grammar reference is CPython's `ast.parse(text, mode="eval")`.**
  - An accepted text must parse there to an equivalent tree under a fixed mapping. For example,
    N0 nests `a and b and c` as `(a and b) and c`, which CPython flattens into one node.
  - Anything uncertain is refused, never approximated. This is why leading whitespace is refused
    and a trailing newline is accepted.
- **Bounds are checked before work**, at each stage:
  - bytes, before lexing;
  - tokens and bracket nesting, while lexing;
  - tree depth and node count, after parsing.

  The defaults reuse the expression limits of this repository's decision-flow language
  (`crates/instinct-flow`): 4096 bytes, 128 tokens, 16 bracket levels, depth 32 and 128 nodes. A
  caller may lower them, never raise them. The token bound also bounds parser recursion.
- **Deliberate narrowings, beyond the specification's list of refusals:**
  - all `**` is refused, where §1.3 only refuses explosive constant arithmetic;
  - optional Python arguments are refused: `round(x, n)`, `int(s, base)`, and `startswith` or
    `endswith` with a start position;
  - list and tuple displays are refused (see Consequences).
- **Ownership**: `assistant-core::n0` owns the parser, the type checker and the evaluator. Monty's
  type checker is not used for N0, either linked or in the worker pool (see Alternatives). Monty
  stays the N1 runtime, outside core. Specification §5 needs amending to match.
- **Parity proof**: the CPython differential test planned for the evaluator also covers syntax.
  Every generated expression the parser accepts must parse in pinned CPython to an equivalent tree.

## Alternatives considered, with evidence

Measured on 2026-12-09 on the development host, in throwaway crates. Their sources, the input
conditions and the raw outputs are in [`0019/`](0019/); the probes read `conditions.tsv` from
`/tmp/o‍pencode/n0-parser-eval/conditions.txt`. Package facts come from the crates.io API on the
same day. "Conditions" are the trial's 30 model-written N0 conditions: 18 distinct texts, some
evaluated on several inputs.

| Candidate | Checked | Result |
| --- | --- | --- |
| Hand-written (`0d93fd04`) | The 30 conditions through `parse` | 28/30 accepted. One text, `fields.currency is not None and fields.currency in ["EUR", "CHF", "USD"]` (used by two conditions), is refused as `n0.collection`; see Consequences. No new crate. About 950 non-blank production lines and 225 test lines. |
| `ruff_python_parser` 0.0.23 | Release binary calling `parse_expression` on the 30 conditions plus 8 extra probes | 30/30 parsed. `x = 1`, `a; b` and ` a` are errors, as in CPython. `lambda`, list comprehensions and `2 ** 10` parse as full Python, so a subset walker over about 30 expression variants is still needed. Over the same §1.2 rules, that walker would also refuse the list text, and it would emit the same specific codes, except for non-expressions (`x = 1`, `a; b`), which come back as generic parse errors. Adds 54 crates to the lockfile (66 in total), including a second `syn` (2.x) and proc-macros. Test binary 2.49 MB, against 0.55 MB for the hand-written one. Build time was not recorded. |
| `ruff_python_parser` publication | crates.io metadata | Published since 2026-06-23; described by its authors as "an internal component crate of Ruff". 0.0.x versions come out weekly (0.0.20 to 0.0.23 between 2026-10-27 and 2026-11-19). Declares `rust-version` 1.98, above the workspace's 1.89. |
| Monty 1.7.0 parser and type checker, linked into core | crates.io dependency lists | `monty` 1.7.0 depends on `ruff_python_parser` ^0.0.21, so its parser is the row above at an older version, and it declares `rust-version` 1.98. `monty-type-checking` 1.7.0 depends on `ty_python_semantic`, `ty_module_resolver`, `ruff_db` and `salsa`. Linking either into core breaks the core boundary. Not built. |
| Monty's type checker in the N1 worker pool | Design check | Validation already sends N1 examples to the pool, so the boundary does not exclude it. It would leave two definitions of what N0 accepts: the checker's types and the in-core evaluator's semantics. §1.3's rules (boolean-only `and`/`or`, guarded optional reads, no mixed-type comparisons) would still need code on our side, and every validation would need a worker round-trip. Not built. |
| `rustpython-parser` | crates.io metadata | Last release 0.4.0 on 2024-08-06. Excluded as unmaintained. |
| `rustpython-ruff_python_parser` 0.16.10 | crates.io metadata | An "unofficial fork for RustPython" of the Ruff parser; declares `rust-version` 1.97. Fork risk on top of Ruff's API instability. Not built. |
| `tree-sitter-python` 0.25.0 | crates.io metadata | Last release 2025-09-11. A C grammar built through `cc`, producing an error-tolerant concrete tree: invalid input yields error nodes, not a refusal. Not built. |
| CPython `ast` in a subprocess | Design check | Exact grammar, but it puts a Python installation in core's validation path. The specification keeps CPython for the CI oracle and the N1 fallback. Not built. |
| Parser generator (pest, lalrpop, chumsky) | Design check | The subset grammar is still written by hand, plus a dependency, with no gain in CPython fidelity. Not built. |

The decision rests on three facts:

- the dependency and MSRV cost of the Ruff parser;
- its declared status as an internal, weekly-versioned component;
- the core boundary.

Diagnostics quality is not a differentiator, except for non-expressions.

## Consequences

- **No new dependency and no MSRV change.** This holds while the N1 worker is built outside the
  workspace. If it moves in, Monty brings the Ruff parser and MSRV 1.98 anyway. The only remaining
  argument against the Ruff parser is then its 0.0.x API instability, and this record should be
  revisited.
- **Effort exceeds the trial's estimate.**
  - The trial report estimated "a bounded few hundred lines of Rust" for parsing, the subset walk
    and guard tracking together. The parser alone is about 950 non-blank lines, and the checker is
    not written.
  - Specification §6 switches N0 to CEL when checker effort exceeds a budget fixed before the
    trial. That budget was judged on the trial's checker, which passed. This record does not
    trigger the switch, but it reports the overrun so the owner can reopen the language choice.
  - Most of the parser's size is the lexer and grammar a parser crate would have supplied, plus
    one refusal path per construct.
- **The risk moves to grammar fidelity**, which the Ruff parser would have carried: a hand-written
  parser can diverge from CPython silently.
  - An independent review on 2026-12-09 found one such false accept before the commit. In
    `any(len(t) for len in xs)`, CPython calls the loop variable, while the parser had already
    resolved `len` as the builtin. Loop names that collide with a callable are now refused.
  - The syntax half of the differential test is the standing guard. It is a prerequisite before
    N0 conditions run in production; until then the parser is reviewed code, not proven parity.
- **Open specification question: literal collections on the right of `in`.**
  - §1.2 allows "`in` on lists and strings", but lists only string, integer, boolean and `None`
    literals.
  - The trial checker accepted list and tuple displays, and counted the list text above as inside
    the subset.
  - With the refusal, the trial's first-attempt score becomes 28/30. That is still above its
    threshold of 27.
  - Before the checker lands, the owner decides one of:
    - allow a list or tuple display of literals on the right of `in` (a small parser addition);
    - keep the refusal and say so in §1.2.

  The `**` and optional-argument narrowings above belong to the same review of §§1.2–1.3.
- **A typed checker remains to be written in core**, owning §1.3's type and guard rules.
- **The parser can be replaced.** If a Ruff parser release later declares a stable API and an MSRV
  the workspace accepts, a replacement maps its tree onto the same subset tree and codes. Callers
  do not change.
- **The trial's own fixtures are not archived yet.** They live under
  `/tmp/o‍pencode/assistant-verif/n0n1/` and in a git-ignored report. Archiving them with the N1
  runtime record is still owed. This record's measurements are archived in [`0019/`](0019/).
