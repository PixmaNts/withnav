#!/usr/bin/env python3
"""Compare resolved WithNav dependency features alone and in the workspace.

Run under the caller's Cargo lock if one is required. Distinct feature sets are
compared separately for production and test dependency edges. This is a
host-platform check, not a proof for every target or individual compilation unit.
"""

import argparse
import json
from pathlib import Path
import re
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
PACKAGE = re.compile(r"^(\S+) v(\S+)(?: \(proc-macro\))?(?: \((.*)\))?$")


def cargo(*args):
    return subprocess.run(
        ["cargo", *args], cwd=ROOT, text=True, encoding="utf-8",
        stdout=subprocess.PIPE, check=True,
    ).stdout


def parse_tree(output, identities):
    features = {}
    for line in output.splitlines():
        if not line:
            continue  # cargo tree separates workspace roots with blank lines
        package, separator, enabled = line.removesuffix(" (*)").partition("|")
        match = PACKAGE.fullmatch(package)
        if not separator or not match:
            raise ValueError(f"unrecognized cargo tree line: {line!r}")
        name, version, location = match.groups()
        candidates = identities.get((name, version), [])
        if location:
            candidates = [item for item in candidates if item[1] == location]
        if len(candidates) != 1:
            raise ValueError(f"ambiguous or missing Cargo package identity for {package}: {candidates}")
        features.setdefault(candidates[0][0], set()).add(frozenset(filter(None, enabled.split(","))))
    return features


def compare(standalone, workspace):
    errors = []
    for package in sorted(standalone):
        if package not in workspace:
            errors.append(f"{package}: missing from workspace tree")
        elif standalone[package] != workspace[package]:
            alone_sets = sorted(sorted(features) for features in standalone[package])
            workspace_sets = sorted(sorted(features) for features in workspace[package])
            errors.append(f"{package}: standalone={alone_sets}, workspace={workspace_sets}")
    return errors


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--manifest-path", default=str(ROOT / "Cargo.toml"))
    args = parser.parse_args()
    manifest = ["--manifest-path", args.manifest_path, "--locked"]
    try:
        metadata = json.loads(cargo("metadata", "--format-version", "1", *manifest))
        identities = {}
        for package in metadata["packages"]:
            location = str(Path(package["manifest_path"]).parent) if package["source"] is None else None
            identities.setdefault((package["name"], package["version"]), []).append((package["id"], location))
        errors = []
        for edges in ("normal,build", "normal,build,dev"):
            tree = ["tree", *manifest, "-e", edges, "--prefix", "none", "--format", "{p}|{f}"]
            alone = parse_tree(cargo(*tree, "-p", "withnav"), identities)
            workspace = parse_tree(cargo(*tree, "--workspace"), identities)
            if not alone:
                raise ValueError(f"WithNav dependency tree is empty for {edges}")
            errors.extend(f"{edges}: {error}" for error in compare(alone, workspace))
    except (subprocess.CalledProcessError, ValueError, KeyError, json.JSONDecodeError) as error:
        print(f"feature comparison failed: {error}", file=sys.stderr)
        return 1
    if errors:
        print("WithNav resolved feature drift:\n" + "\n".join(errors), file=sys.stderr)
        return 1
    print("withnav_resolved_features_match_standalone: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
