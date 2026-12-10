import json
import subprocess
import tempfile
import unittest
from pathlib import Path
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
        "name": target.replace("-", "_"),
        "pkg": target,
        "dep_kinds": [{"kind": kind, "target": target_platform}],
    })


def fixture():
    metadata = {"packages": [], "workspace_members": [], "resolve": {"nodes": []}}
    for name in boundaries.WITHNAV_MEMBERS | boundaries.ASSISTANT_MEMBERS | boundaries.PROTOTYPE_MEMBERS:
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
        ("withnav", "withnav-session-http"), ("assistant", "withnav-session-http"),
        ("withnav-session-http", "withnav-harness"),
        ("withnav-session-http", "withnav-client-api"),
        # The prototype as it is today: the coordinator depends on the WithNav root until the
        # prototype is retired, and the prototype server on the coordinator and the assistant.
        ("assistant-poc-coordinator", "withnav"), ("assistant-poc", "assistant-poc-coordinator"),
        ("assistant-poc", "assistant-poc-app"), ("assistant-poc", "assistant"),
        ("assistant-poc-app", "assistant-poc-engine"), ("assistant-poc-app", "assistant-poc-store"),
        ("assistant-poc-app", "assistant-poc-mail"), ("assistant-poc-app", "assistant-poc-model"),
        ("assistant-poc-engine", "assistant-core"), ("assistant-poc-mail", "assistant"),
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

    def test_prototype_may_reach_the_withnav_root_but_production_assistant_may_not(self):
        metadata = fixture()
        self.assertEqual(boundaries.check(metadata), [])
        for source in sorted(boundaries.ASSISTANT_MEMBERS):
            with self.subTest(source=source):
                metadata = fixture()
                edge(metadata, source, "withnav")
                self.assert_error(metadata, f"assistant dependency on WithNav root: {source} reaches withnav")

    def test_production_assistant_never_reaches_the_prototype(self):
        for kind in (None, "build", "dev"):
            with self.subTest(kind=kind):
                metadata = fixture()
                edge(metadata, "assistant-engine", "assistant-poc-store", kind)
                self.assert_error(metadata, "assistant dependency on the prototype: assistant-engine reaches assistant-poc-store")

    def test_withnav_reaches_neither_assistant_nor_prototype(self):
        for target in ("assistant-poc-coordinator", "assistant-poc-store", "assistant"):
            for source in ("withnav-session-http", "withnav-harness", "instinct-flow"):
                with self.subTest(source=source, target=target):
                    metadata = fixture()
                    edge(metadata, source, target, "build")
                    self.assert_error(metadata, f"non-assistant dependency: {source} reaches {target}")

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


class TestSupportCargoFixtures(unittest.TestCase):
    def metadata(self, app_manifest, helper_manifest=None, workspace_dependencies="", *, engine_default=False, nonmember_helper=False):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            members = ['"app"', '"engine"']
            if helper_manifest is not None and not nonmember_helper:
                members.append('"helper"')
            (root / "Cargo.toml").write_text(
                f'[workspace]\nresolver = "2"\nmembers = [{", ".join(members)}]\n'
                + ('exclude = ["helper"]\n' if nonmember_helper else '')
                + workspace_dependencies, encoding="utf-8"
            )
            self.package(root, "engine", '''[package]
name = "assistant-engine"
version = "0.1.0"
edition = "2024"
[features]
test-support = []
''' + ('default = ["test-support"]\n' if engine_default else ''))
            self.package(root, "app", app_manifest)
            if helper_manifest is not None:
                self.package(root, "helper", helper_manifest)
            result = subprocess.run(
                ["cargo", "metadata", "--format-version", "1", "--offline", "--all-features"],
                cwd=root, capture_output=True, text=True, encoding="utf-8", check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            return json.loads(result.stdout)

    @staticmethod
    def package(root, directory, manifest):
        path = root / directory
        (path / "src").mkdir(parents=True)
        (path / "Cargo.toml").write_text(manifest, encoding="utf-8")
        (path / "src/lib.rs").write_text("", encoding="utf-8")

    def assert_rejected(self, metadata):
        self.assertTrue(boundaries.check_engine_test_support(metadata))

    def test_direct_normal_and_build_rejected(self):
        for section in ("dependencies", "build-dependencies"):
            with self.subTest(section=section):
                self.assert_rejected(self.metadata(f'''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[{section}]
assistant-engine = {{ path = "../engine", features = ["test-support"] }}
'''))

    def test_renamed_optional_weak_and_alias_forwarding_rejected(self):
        self.assert_rejected(self.metadata('''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[dependencies]
eng = { package = "assistant-engine", path = "../engine", optional = true }
[features]
enable = ["dep:eng"]
forward = ["eng?/test-support"]
alias = ["forward"]
'''))

    def test_transitive_feature_alias_and_workspace_inheritance_rejected(self):
        self.assert_rejected(self.metadata('''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[dependencies]
helper = { path = "../helper", features = ["outer"] }
''', '''[package]
name = "helper"
version = "0.1.0"
edition = "2024"
[dependencies]
eng = { workspace = true }
[features]
inner = ["eng/test-support"]
outer = ["inner"]
''', '''[workspace.dependencies]
eng = { package = "assistant-engine", path = "engine" }
'''))

    def test_inherited_features_and_platform_dependency_rejected(self):
        self.assert_rejected(self.metadata('''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[target.'cfg(windows)'.build-dependencies]
eng = { workspace = true }
''', workspace_dependencies='''[workspace.dependencies]
eng = { package = "assistant-engine", path = "engine", features = ["test-support"] }
'''))

    def test_transitive_default_feature_rejected(self):
        self.assert_rejected(self.metadata('''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[build-dependencies]
helper = { path = "../helper" }
''', '''[package]
name = "helper"
version = "0.1.0"
edition = "2024"
[dependencies]
eng = { package = "assistant-engine", path = "../engine", optional = true }
[features]
default = ["dep:eng", "eng/test-support"]
'''))

    def test_engine_default_rejected_without_dependents(self):
        metadata = self.metadata('''[package]
name = "app"
version = "0.1.0"
edition = "2024"
''', engine_default=True)
        errors = boundaries.check_engine_test_support(metadata)
        self.assertIn("production test-support: assistant-engine default enables test-support", errors)

    def test_nonmember_custom_library_name_rejected(self):
        metadata = self.metadata('''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[dependencies]
helper = { path = "../helper" }
''', '''[package]
name = "helper"
version = "0.1.0"
edition = "2024"
[lib]
name = "different_library_name"
[dependencies]
eng = { package = "assistant-engine", path = "../engine", features = ["test-support"] }
''', nonmember_helper=True)
        self.assert_rejected(metadata)
        self.assertTrue(any("helper -> assistant-engine" in error for error in boundaries.check_engine_test_support(metadata)))

    def test_same_name_packages_different_paths_do_not_cross_match(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "Cargo.toml").write_text('''[workspace]
resolver = "2"
members = ["app", "engine"]
exclude = ["safe", "unsafe"]
''', encoding="utf-8")
            self.package(root, "engine", '''[package]
name = "assistant-engine"
version = "0.1.0"
edition = "2024"
[features]
test-support = []
''')
            self.package(root, "app", '''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[dependencies]
safe = { package = "helper", path = "../safe" }
[dev-dependencies]
unsafe_helper = { package = "helper", path = "../unsafe" }
''')
            self.package(root, "safe", '''[package]
name = "helper"
version = "0.1.0"
edition = "2024"
''')
            self.package(root, "unsafe", '''[package]
name = "helper"
version = "0.2.0"
edition = "2024"
[dependencies]
assistant-engine = { path = "../engine", features = ["test-support"] }
''')
            result = subprocess.run(
                ["cargo", "metadata", "--format-version", "1", "--offline", "--all-features"],
                cwd=root, capture_output=True, text=True, encoding="utf-8", check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(boundaries.check_engine_test_support(json.loads(result.stdout)), [])

    def test_dev_only_activation_allowed_even_with_normal_engine_edge(self):
        metadata = self.metadata('''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[dependencies]
assistant-engine = { path = "../engine" }
[dev-dependencies]
assistant-engine = { path = "../engine", features = ["test-support"] }
''')
        self.assertEqual(boundaries.check_engine_test_support(metadata), [])

    def test_dev_only_forwarding_feature_allowed(self):
        metadata = self.metadata('''[package]
name = "app"
version = "0.1.0"
edition = "2024"
[dev-dependencies]
eng = { package = "assistant-engine", path = "../engine" }
[features]
test-fixtures = ["eng/test-support"]
''')
        self.assertEqual(boundaries.check_engine_test_support(metadata), [])


if __name__ == "__main__":
    unittest.main()
