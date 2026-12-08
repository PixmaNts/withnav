import json
import subprocess
import unittest
from unittest.mock import patch

import check_assistant_boundaries as boundaries


def add_package(metadata, name, *, workspace=False):
    metadata["packages"].append({"id": name, "name": name})
    metadata["resolve"]["nodes"].append({"id": name, "deps": []})
    if workspace:
        metadata["workspace_members"].append(name)


def edge(metadata, source, target, kind=None, target_platform=None):
    node = next(node for node in metadata["resolve"]["nodes"] if node["id"] == source)
    node["deps"].append({
        "pkg": target,
        "dep_kinds": [{"kind": kind, "target": target_platform}],
    })


def fixture():
    metadata = {"packages": [], "workspace_members": [], "resolve": {"nodes": []}}
    for name in boundaries.WITHNAV_MEMBERS | boundaries.ASSISTANT_MEMBERS:
        add_package(metadata, name, workspace=True)
    for name in ("serde", "serde_json", "sha2", "tokio", "rusqlite", "reqwest", "axum", "nix"):
        add_package(metadata, name)
    for source, target in (
        ("withnav", "withnav-harness"), ("withnav", "withnav-tui"),
        ("withnav-tui", "withnav-client"), ("withnav-client", "withnav-client-api"),
        ("withnav-client-state", "withnav-client-api"),
        ("withnav-harness", "withnav-provider"), ("withnav-harness", "instinct-flow"),
        ("withnav-provider", "withnav-client-api"),
        ("assistant", "withnav-harness"), ("assistant", "assistant-engine"),
        ("assistant", "assistant-core"), ("assistant", "assistant-api"),
        ("assistant-api", "serde"), ("assistant-core", "assistant-api"),
        ("assistant-core", "serde_json"), ("assistant-core", "sha2"),
        ("assistant-engine", "assistant-core"), ("assistant-engine", "assistant-api"),
        ("assistant-engine", "tokio"), ("assistant-engine", "rusqlite"),
        ("assistant-engine", "reqwest"), ("assistant-n1-worker", "assistant-api"),
        ("assistant-launcher", "assistant-api"),
    ):
        edge(metadata, source, target)
    edge(metadata, "assistant-launcher", "nix", target_platform="cfg(target_os = \"linux\")")
    return metadata


class AssistantBoundaries(unittest.TestCase):
    def assert_error(self, metadata, text):
        self.assertTrue(any(text in error for error in boundaries.check(metadata)), boundaries.check(metadata))

    def test_realistic_allowed_graph(self):
        self.assertEqual(boundaries.check(fixture()), [])

    def test_assistant_dependencies_cover_every_member(self):
        metadata = fixture()
        add_package(metadata, "new-member", workspace=True)
        edge(metadata, "new-member", "assistant-api")
        self.assert_error(metadata, "unexpected=['new-member']")
        self.assert_error(metadata, "non-assistant dependency: new-member reaches assistant-api")
        metadata = fixture()
        metadata["workspace_members"].remove("withnav-tui")
        self.assert_error(metadata, "missing=['withnav-tui']")

    def test_assistant_dependencies_no_reverse_edge_all_kinds_and_targets(self):
        for kind in (None, "build", "dev"):
            for target in (None, 'cfg(windows)', 'cfg(unix)'):
                with self.subTest(kind=kind, target=target):
                    metadata = fixture()
                    edge(metadata, "withnav-client", "assistant-api", kind, target)
                    self.assert_error(metadata, "non-assistant dependency: withnav-client reaches assistant-api")

    def test_transitive_normal_and_build_edges_but_not_dev_edges(self):
        for kind in (None, "build", "dev"):
            with self.subTest(kind=kind):
                metadata = fixture()
                edge(metadata, "withnav-client", "assistant-api", kind)
                errors = boundaries.check(metadata)
                self.assertTrue(any("non-assistant dependency: withnav-tui reaches" in error for error in errors) == (kind != "dev"), errors)
                self.assert_error(metadata, "non-assistant dependency: withnav-client reaches")

    def test_mixed_dep_kinds_include_normal(self):
        metadata = fixture()
        edge(metadata, "withnav-client", "assistant-api", "dev")
        node = next(node for node in metadata["resolve"]["nodes"] if node["id"] == "withnav-client")
        node["deps"][-1]["dep_kinds"].append({"kind": None, "target": "cfg(windows)"})
        self.assert_error(metadata, "non-assistant dependency: withnav-tui reaches assistant-api")

    def test_assistant_dependencies_no_nav_root(self):
        for kind in (None, "build", "dev"):
            with self.subTest(kind=kind):
                metadata = fixture()
                edge(metadata, "assistant", "withnav", kind, "cfg(windows)")
                self.assert_error(metadata, "assistant dependency on WithNav root: assistant reaches withnav")

    def test_assistant_engine_excludes_harness_and_axum(self):
        for target in ("withnav-harness", "axum", "withnav-provider", "assistant-launcher"):
            with self.subTest(target=target):
                metadata = fixture()
                edge(metadata, "assistant-engine", target, "build", "cfg(windows)")
                label = "engine boundary" if target in ("withnav-harness", "axum") else "engine workspace dependency"
                self.assert_error(metadata, f"{label}: assistant-engine reaches")

    def test_assistant_pure_crates_exclude_io_dependencies(self):
        for source in ("assistant-api", "assistant-core"):
            for target in ("tokio", "reqwest", "rusqlite", "axum"):
                with self.subTest(source=source, target=target):
                    metadata = fixture()
                    edge(metadata, source, target, "dev", "cfg(windows)")
                    self.assert_error(metadata, f"pure crate boundary: {source} reaches {target}")

    def test_pure_crates_workspace_allow_lists(self):
        for source, target in (("assistant-api", "assistant-core"), ("assistant-core", "instinct-flow")):
            with self.subTest(source=source):
                metadata = fixture()
                edge(metadata, source, target)
                self.assert_error(metadata, "workspace dependency")

    def test_assistant_worker_and_launcher_dependencies_are_narrow(self):
        for source, targets in (
            ("assistant-n1-worker", ("tokio", "reqwest", "rusqlite", "axum", "assistant-engine", "withnav-harness", "withnav-client")),
            ("assistant-launcher", ("reqwest", "rusqlite", "assistant-engine", "withnav-harness", "withnav-client")),
        ):
            for target in targets:
                with self.subTest(source=source, target=target):
                    metadata = fixture()
                    edge(metadata, source, target, "dev", "cfg(windows)")
                    self.assert_error(metadata, f"{source} reaches {target}")

    def test_transitive_io_and_ignored_dependency_dev_edges(self):
        metadata = fixture()
        add_package(metadata, "codec")
        edge(metadata, "assistant-api", "codec")
        edge(metadata, "codec", "tokio", "dev")
        self.assertEqual(boundaries.check(metadata), [])
        edge(metadata, "codec", "tokio", "build", "cfg(windows)")
        self.assert_error(metadata, "pure crate boundary: assistant-api reaches tokio")

    def test_dependency_dev_edge_does_not_poison_dependents(self):
        metadata = fixture()
        edge(metadata, "assistant-api", "withnav", "dev")
        errors = boundaries.check(metadata)
        self.assertTrue(any("assistant dependency on WithNav root: assistant-api reaches" in error for error in errors))
        self.assertFalse(any("assistant dependency on WithNav root: assistant-core reaches" in error for error in errors), errors)

    def test_cross_target_paths_are_conservative(self):
        metadata = fixture()
        add_package(metadata, "cross-target-helper")
        edge(metadata, "assistant-api", "cross-target-helper", target_platform="cfg(windows)")
        edge(metadata, "cross-target-helper", "tokio", target_platform="cfg(unix)")
        self.assert_error(metadata, "pure crate boundary: assistant-api reaches tokio")

    def test_metadata_command_explicit_utf8_all_features_and_targets(self):
        metadata = fixture()
        metadata["packages"][0]["description"] = "données – 日本語"
        result = subprocess.CompletedProcess([], 0, json.dumps(metadata, ensure_ascii=False), "")
        with patch.object(boundaries.subprocess, "run", return_value=result) as run:
            self.assertEqual(boundaries.main(), 0)
        args, kwargs = run.call_args
        self.assertIn("--all-features", args[0])
        self.assertNotIn("--filter-platform", args[0])
        self.assertEqual(kwargs["encoding"], "utf-8")
        self.assertTrue(kwargs["text"])


if __name__ == "__main__":
    unittest.main()
