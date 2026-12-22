# N0 expressions are parsed by a hand-written subset parser in `assistant-core`

Date: 2026-12-09

Status: Accepted; in service. Specification: [05-code-n0-n1.md](../architecture/assistant-tech/05-code-n0-n1.md)
§1. The « §5 » and « §6 » quoted below are sections of its first version: §5 asked to try Monty's parser and
type checker first, §6 set the trial of 2026-12-08 and its thresholds. Implemented in `crates/assistant-core/src/n0/` on branch `assistant/n0`: commit
`0d93fd04`, written before this record and kept unchanged, then commit `4a6cab7c`, which adds
literal lists after `in` (see Consequences).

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
  - list displays are accepted only as a non-empty list of literals forming the whole right
    operand of `in` or `not in`; tuple, set and dict displays, and lists anywhere else, are refused
    (see Consequences).
- **Ownership**: `assistant-core::n0` owns the parser, the type checker and the evaluator. Monty's
  type checker is not used for N0, either linked or in the worker pool (see Alternatives). Monty
  stays the N1 runtime, outside core. Specification §5 needs amending to match.
- **Parity proof**: the CPython differential test planned for the evaluator also covers syntax.
  Every generated expression the parser accepts must parse in pinned CPython to an equivalent tree.
  A hand-picked version of that comparison exists today (see "Alternatives considered, with
  evidence"); the generated sweep does not.

## Alternatives considered, with evidence

Measured on 2026-12-09 on the development host, in throwaway crates. Their sources, the input
conditions and the raw outputs are in [`0019/`](0019/); the probes read `conditions.tsv` from
`/tmp/o‍pencode/n0-parser-eval/conditions.txt`. Package facts come from the crates.io API on the
same day. "Conditions" are the trial's 30 model-written N0 conditions: 18 distinct texts, some
evaluated on several inputs.

| Candidate | Checked | Result |
| --- | --- | --- |
| Hand-written (`0d93fd04`) | The 30 conditions through `parse` | 28/30 accepted. One text, `fields.currency is not None and fields.currency in ["EUR", "CHF", "USD"]` (used by two conditions), is refused as `n0.collection`; see Consequences. No new crate. 898 production and 224 test lines (non-blank, non-comment; 949 production lines with comments). |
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

After the list-literal addition (`4a6cab7c`), the same runs give:

- the hand-written parser accepts the 30 conditions (30/30, [`0019/results-list-literals.txt`]);
- on 59 hand-picked probes (the 18 distinct condition texts, list and precedence cases, and 14
  refusal cases), every one of the 45 accepted texts parses in CPython 3.14.10 to the same tree
  under the fixed mapping ([`0019/cpython-compare/`](0019/cpython-compare/)). Of the 14 refused
  texts, 13 are valid Python that N0 deliberately does not accept; `"a\n "` is a CPython
  indentation error.
- an independent review of 2026-12-09 ran about 730,000 adversarial texts around `in [...]`
  through both sides: none of the 18,527 N0 acceptances had a different CPython tree. It found
  one older false accept, whitespace after a trailing newline, fixed in `4a6cab7c`.

[`0019/results-list-literals.txt`]: 0019/results-list-literals.txt

## Consequences

- **No new dependency and no MSRV change.** This holds while the N1 worker is built outside the
  workspace. If it moves in, Monty brings the Ruff parser and MSRV 1.98 anyway. The only remaining
  argument against the Ruff parser is then its 0.0.x API instability, and this record should be
  revisited.
- **Effort against the trial's budget: the trial is not a waiver.**
  - Specification §6 switches N0 to CEL when checker effort exceeds "a budget fixed before the
    trial". No figure was fixed. Neither the specification, the oracle notes written before the
    trial, nor the trial directory gives one, and the 2026-12-03 review of the specification had
    already flagged it: "no checker-effort budget triggering CEL".
  - The trial report nevertheless rules "Checker effort within budget … pass — N0 stays Python, no
    CEL switch". It gives two figures: "~250 lines of throwaway Python" for its checker, and "a
    bounded few hundred lines of Rust in `assistant-core`, matching the pre-trial budget" for the
    production checker. That budget exists nowhere, so this record treats the report's pass on
    effort as unsupported. It is not a waiver for the production effort.
  - Measured on 2026-12-09, in non-blank lines, excluding comments, Python docstrings and Rust doc
    comments:

    | Part | Trial checker (`checker-round.py`, Python) | Production (`assistant-core::n0`, Rust) |
    | --- | --- | --- |
    | Lexing and grammar | 0: CPython's `ast` module | included in the next row |
    | Subset rules and refusals | 61 | 898 at `0d93fd04`; 951 at `4a6cab7c` |
    | Type and guard checks | 61 | not written |
    | Evaluator | 62 | not written |
    | Tests | none | 224 at `0d93fd04`; 256 at `4a6cab7c` |

  - The syntax stage alone is already above "a few hundred lines". The checker and the evaluator
    cannot be measured until they exist. Time spent was not recorded.
  - Most of the syntax stage is the lexer and grammar that CPython supplied to the trial for free,
    plus one refusal path per construct.
  - Whether the overrun reopens the language choice (and the CEL clause) is the owner's decision.
    This record does not decide it.
- **The risk moves to grammar fidelity**, which the Ruff parser would have carried: a hand-written
  parser can diverge from CPython silently.
  - An independent review on 2026-12-09 found one such false accept before the commit. In
    `any(len(t) for len in xs)`, CPython calls the loop variable, while the parser had already
    resolved `len` as the builtin. Loop names that collide with a callable are now refused.
  - The syntax half of the differential test is the standing guard. It is a prerequisite before
    N0 conditions run in production; until then the parser is reviewed code, not proven parity.
- **Literal lists on the right of `in` are accepted, in a bounded form.**
  - Checked against the sources on 2026-12-09:
    - §1.2 allows "`in` on lists and strings", and its list of literals names only string,
      integer, boolean and `None`: it neither names nor refuses list displays;
    - §1.3 does not list list displays among the refusals;
    - the oracle, written before any model code, describes condition C14 of
      [`conditions.tsv`](0019/conditions.tsv) as "currency is in the list of accepted currencies
      EUR, CHF, USD";
    - the trial checker accepted list displays and counted that text as inside the subset.

    Nothing contradicts a literal list after `in`, and the oracle and the trial assume one, so the
    parser accepts it. This stays provisional until the owner confirms the §1.2 wording below.
  - The accepted form is narrow:
    - the list is non-empty;
    - its elements are string, integer (optionally negated), boolean or `None` literals,
      optionally in parentheses (`[(1)]` gives the same CPython tree as `[1]`);
    - it is the whole right operand of `in` or `not in`.

    `x in [y]`, `x in []`, `x in [1] + y`, `x in [1][0]`, `x == [1]`, a list as the iterable of
    `any`/`all`, tuples, sets and dicts stay refused, as `n0.collection`.
  - Before this change, the 30 conditions scored 28/30, still above the trial's threshold of 27.
  - Proposed wording for §1.2: "a list of literals as the right operand of `in` / `not in`
    (`fields.currency in ["EUR", "CHF"]`)".
  - Tuples were also accepted by the trial checker. They stay refused until the owner asks for
    them. The `**` and optional-argument narrowings above remain for the owner's review of
    §§1.2–1.3.
- **A typed checker remains to be written in core**, owning §1.3's type and guard rules.
- **The parser can be replaced.** If a Ruff parser release later declares a stable API and an MSRV
  the workspace accepts, a replacement maps its tree onto the same subset tree and codes. Callers
  do not change.
- **The trial's own fixtures are not archived yet.** They live under
  `/tmp/o‍pencode/assistant-verif/n0n1/` and in a git-ignored report. Archiving them with the N1
  runtime record is still owed. This record's measurements are archived in [`0019/`](0019/).

## Notes

2026-12-22. The type and guard checker and the evaluator are written, in `crates/assistant-core/src/n0/`, and a
test compares the evaluator with recorded CPython results. N0 also has `is_set(x)`. The workspace now
declares Rust 1.98, and Monty is in it through `assistant-n1-worker`; the parser stayed. The
specification describes N0 with literal lists after `in`.
