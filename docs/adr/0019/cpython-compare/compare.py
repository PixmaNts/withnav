"""Compares n0.txt (N0 probe) with cpython.txt line by line; every N0 acceptance must match CPython's tree."""
import json, sys
probes = [json.loads(l) for l in open("probes.jsonl")]
n0 = open("n0.txt").read().splitlines()
cp = open("cpython.txt").read().splitlines()
assert len(probes) == len(n0) == len(cp)
accepted = same = 0
for text, a, c in zip(probes, n0, cp):
    if a.startswith("ACCEPT\t"):
        accepted += 1
        if c.startswith("TREE\t") and a[7:] == c[5:]:
            same += 1
        else:
            print("MISMATCH", repr(text), a, c)
    else:
        print("refused", repr(text), a.split("\t")[1], "| cpython:", c.split("\t")[0])
print(f"{len(probes)} probes, {accepted} accepted, {same} identical CPython trees")
sys.exit(0 if accepted == same else 1)
