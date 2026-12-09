# N0 against CPython: hand-picked syntax comparison

Each line of `probes.jsonl` is one expression as a JSON string.

- `n0-dump-main.rs` is the `main.rs` of a throwaway crate that depends on `assistant-core` and
  `serde_json`. It prints `ACCEPT\t<tree>` or `REFUSE\t<code>` per probe (`n0.txt`).
- `cpython.py` prints CPython's tree in the same S-expression form, from
  `ast.parse(text, mode="eval")` (`cpython.txt`). N0 nests `and`/`or` to the left, so CPython's
  flat boolean nodes are nested the same way. Constructs the mapping does not cover print `OUTSIDE`.
- `compare.py` checks that every N0 acceptance has the identical CPython tree, and lists the
  refusals with CPython's verdict. It exits non-zero on a mismatch.

Run on 2026-12-09 with CPython 3.14.10 and `assistant-core` at commit `4a6cab7c`:

    cargo run -q -- probes.jsonl > n0.txt      # in the throwaway crate
    python3 cpython.py probes.jsonl > cpython.txt
    python3 compare.py                         # 59 probes, 45 accepted, 45 identical CPython trees
