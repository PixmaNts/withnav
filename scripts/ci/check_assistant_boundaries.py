#!/usr/bin/env python3
"""Check workspace dependency boundaries across all Cargo dependency kinds."""

import json
from pathlib import Path
import subprocess
import sys


ROOT = Path(__file__).resolve().parents[2]
WITHNAV_MEMBERS = frozenset({
    "withnav", "withnav-harness", "withnav-provider", "withnav-client-api",
    "withnav-client", "withnav-client-state", "withnav-tui", "instinct-flow",
})
ASSISTANT_MEMBERS = frozenset({
    "assistant", "assistant-api", "assistant-core", "assistant-engine",
    "assistant-n1-worker", "assistant-launcher",
})
IO_DEPENDENCIES = frozenset({"tokio", "reqwest", "rusqlite", "axum"})


def check(metadata):
    packages = {package["id"]: package for package in metadata["packages"]}
    member_ids = set(metadata["workspace_members"])
    members = {packages[id]["name"]: id for id in member_ids}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    errors = []
    expected = WITHNAV_MEMBERS | ASSISTANT_MEMBERS
    if set(members) != expected or len(members) != len(metadata["workspace_members"]):
        errors.append(
            "workspace member closure differs: "
            f"missing={sorted(expected - set(members))}, "
            f"unexpected={sorted(set(members) - expected)}"
        )

    def reachable(id):
        # A member's own dev dependencies are built for its tests, but a
        # dependency's dev dependencies are not built for its dependents.
        # Include every target and enabled feature: mixing target-specific
        # paths is conservative, so an impossible cross-target path may fail.
        seen = set()
        pending = [(id, True)]
        while pending:
            current, source = pending.pop()
            if current in seen:
                continue
            seen.add(current)
            for dep in nodes[current]["deps"]:
                if any(source or kind["kind"] != "dev" for kind in dep["dep_kinds"]):
                    pending.append((dep["pkg"], False))
        return seen - {id}

    def forbid(source, forbidden, label, *, workspace_only=False):
        if source not in members:
            return
        found = sorted({
            packages[id]["name"] for id in reachable(members[source])
            if (not workspace_only or id in member_ids) and packages[id]["name"] in forbidden
        })
        if found:
            errors.append(f"{label}: {source} reaches {', '.join(found)}")

    # Inspect unexpected members too: closure errors must not hide reverse edges.
    for name in sorted(set(members) - ASSISTANT_MEMBERS):
        forbid(name, ASSISTANT_MEMBERS, "non-assistant dependency", workspace_only=True)
    for name in sorted(ASSISTANT_MEMBERS):
        forbid(name, {"withnav"}, "assistant dependency on WithNav root")
    forbid("assistant-engine", {"withnav-harness", "axum"}, "engine boundary")
    for name in ("assistant-api", "assistant-core"):
        forbid(name, IO_DEPENDENCIES | {"withnav-harness", "withnav"}, "pure crate boundary")
    forbid("assistant-api", set(members), "API workspace dependency", workspace_only=True)
    forbid("assistant-core", set(members) - {"assistant-api"}, "core workspace dependency", workspace_only=True)
    forbid("assistant-engine", set(members) - {"assistant-api", "assistant-core"}, "engine workspace dependency", workspace_only=True)
    forbid("assistant-n1-worker", IO_DEPENDENCIES | {"assistant-engine", "withnav-harness"}, "worker boundary")
    forbid("assistant-launcher", {"rusqlite", "reqwest", "assistant-engine", "withnav-harness"}, "launcher boundary")
    for name in ("assistant-n1-worker", "assistant-launcher"):
        forbid(name, set(members) - {"assistant-api"}, "process workspace dependency", workspace_only=True)
    return errors


def main():
    result = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked", "--all-features"],
        cwd=ROOT, capture_output=True, text=True, encoding="utf-8", check=False,
    )
    if result.returncode:
        sys.stderr.write(result.stderr)
        return result.returncode
    errors = check(json.loads(result.stdout))
    if errors:
        for error in errors:
            print(error, file=sys.stderr)
        return 1
    print("assistant dependency boundaries: ok")
    return 0


if __name__ == "__main__":
    sys.exit(main())
