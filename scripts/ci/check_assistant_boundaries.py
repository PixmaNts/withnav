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
    "withnav-session-http",
})
ASSISTANT_MEMBERS = frozenset({
    "assistant", "assistant-api", "assistant-core", "assistant-engine",
    "assistant-n1-worker", "assistant-launcher",
})
# The proof-of-concept crates, to be retired. They may depend on the assistant
# crates and, for now, on the WithNav root (the prototype coordinator serves
# WithNav's own routes); neither WithNav nor the production assistant may
# depend on them.
PROTOTYPE_MEMBERS = frozenset({
    "assistant-poc", "assistant-poc-app", "assistant-poc-coordinator",
    "assistant-poc-engine", "assistant-poc-mail", "assistant-poc-model",
    "assistant-poc-store",
})
IO_DEPENDENCIES = frozenset({"tokio", "reqwest", "rusqlite", "axum"})


def check_engine_test_support(metadata):
    """Conservatively inspect every possible production feature declaration.

    Cargo metadata's resolved feature list unifies dev features and cannot
    prove this boundary. Inspect declarations instead, treating every feature
    of a production-reachable package as potentially enabled. Platform paths
    are combined conservatively, including optional and weak dependencies.
    """
    packages = {package["id"]: package for package in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    edges = {}
    errors = []
    for id, package in packages.items():
        edges[id] = []
        for dep in package.get("dependencies", []):
            if dep["kind"] == "dev":
                continue
            alias = (dep.get("rename") or dep["name"]).replace("-", "_")
            # A resolved edge's name can be the target's custom library name,
            # not the manifest dependency key. Match package identity and
            # dependency kind/target instead; ambiguous matches are retained.
            targets = set()
            for resolved in nodes.get(id, {}).get("deps", []):
                target = resolved["pkg"]
                candidate = packages[target]
                if candidate["name"] != dep["name"]:
                    continue
                if dep.get("path") is not None:
                    if Path(candidate["manifest_path"]).parent.resolve() != Path(dep["path"]).resolve():
                        continue
                elif candidate.get("source") != dep.get("source"):
                    continue
                if not any(kind["kind"] == dep["kind"] and kind["target"] == dep.get("target")
                           for kind in resolved["dep_kinds"]):
                    continue
                targets.add(target)
            # Cargo resolves all features of workspace members, but does not
            # activate every optional feature of their registry dependencies.
            if not targets and (id in metadata["workspace_members"] or not dep.get("optional")):
                errors.append(f"cannot resolve production dependency: {package['name']} -> {alias}")
            edges[id].extend((alias, target, dep) for target in targets)

    reachable = set()
    pending = list(metadata["workspace_members"])
    while pending:
        id = pending.pop()
        if id in reachable:
            continue
        reachable.add(id)
        pending.extend(target for _, target, _ in edges[id])

    # A bad feature is test-support itself or an alias that can forward it.
    bad = {id: set() for id in packages}
    for id, package in packages.items():
        if package["name"] == "assistant-engine":
            bad[id].add("test-support")
    changed = True
    while changed:
        changed = False
        for id in reachable:
            for feature, entries in packages[id].get("features", {}).items():
                if feature in bad[id]:
                    continue
                for entry in entries:
                    if "/" in entry:
                        alias, forwarded = entry.split("/", 1)
                        alias = alias.removesuffix("?").replace("-", "_")
                        unsafe = any(alias == name and forwarded in bad[target]
                                     for name, target, _ in edges[id])
                    else:
                        unsafe = not entry.startswith("dep:") and entry in bad[id]
                    if unsafe:
                        bad[id].add(feature)
                        changed = True
                        break

    for id in metadata["workspace_members"]:
        if packages[id]["name"] == "assistant-engine" and "default" in bad[id]:
            errors.append("production test-support: assistant-engine default enables test-support")
    for id in reachable:
        package = packages[id]
        for alias, target, dep in edges[id]:
            unsafe_features = set(dep.get("features", [])) & bad[target]
            if dep.get("uses_default_features") and "default" in bad[target]:
                unsafe_features.add("default")
            forwarded = set()
            for feature, entries in package.get("features", {}).items():
                for entry in entries:
                    if "/" not in entry:
                        continue
                    name, target_feature = entry.split("/", 1)
                    if name.removesuffix("?").replace("-", "_") == alias and target_feature in bad[target]:
                        forwarded.add(feature)
            if unsafe_features or forwarded:
                errors.append(
                    f"production test-support: {package['name']} -> {packages[target]['name']} "
                    f"(dependency features={sorted(unsafe_features)}, forwarding features={sorted(forwarded)})"
                )
    return sorted(set(errors))


def check(metadata):
    packages = {package["id"]: package for package in metadata["packages"]}
    member_ids = set(metadata["workspace_members"])
    members = {packages[id]["name"]: id for id in member_ids}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    errors = []
    expected = WITHNAV_MEMBERS | ASSISTANT_MEMBERS | PROTOTYPE_MEMBERS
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
    assistant_side = ASSISTANT_MEMBERS | PROTOTYPE_MEMBERS
    for name in sorted(set(members) - assistant_side):
        forbid(name, assistant_side, "non-assistant dependency", workspace_only=True)
    for name in sorted(ASSISTANT_MEMBERS):
        forbid(name, {"withnav"}, "assistant dependency on WithNav root")
        forbid(name, PROTOTYPE_MEMBERS, "assistant dependency on the prototype", workspace_only=True)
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
    return errors + check_engine_test_support(metadata)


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
