"""Writes `case_cpython.tsv`: CPython's `upper()` and `lower()` of every code point either changes,
as hexadecimal code points (`code\tupper\tlower`); and `sigma_cpython.tsv`: for every code point c,
whether CPython's `lower()` writes a final sigma in `1cΣ`, `acΣ`, `aΣc` and `aΣcb` (four 0/1
digits), for the code points that differ from an uncased, non-ignorable character (`0011`). Those four contexts expose a difference in c's Cased or
Case_Ignorable property, which decides final sigma. Run under the project's memory cap:

    systemd-run --user --scope -p MemoryMax=2G python3 case_mapping.py
"""

with open("case_cpython.tsv", "w") as out:
    for cp in range(0x110000):
        if 0xD800 <= cp <= 0xDFFF:
            continue
        c = chr(cp)
        if c.upper() != c or c.lower() != c:
            hexes = [" ".join(f"{ord(ch):x}" for ch in s) for s in (c.upper(), c.lower())]
            out.write(f"{cp:x}\t{hexes[0]}\t{hexes[1]}\n")

PROBES = ("1{}\u03a3", "a{}\u03a3", "a\u03a3{}", "a\u03a3{}b")
with open("sigma_cpython.tsv", "w") as out:
    for cp in range(0x110000):
        if 0xD800 <= cp <= 0xDFFF:
            continue
        bits = "".join("1" if "\u03c2" in p.format(chr(cp)).lower() else "0" for p in PROBES)
        if bits != "0011":
            out.write(f"{cp:x}\t{bits}\n")
