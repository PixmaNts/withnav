"""Run under the host Cargo lock; these tests invoke Cargo without taking it again."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import check_withnav_features as parity


def write(path, text):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


class WithnavFeatureParity(unittest.TestCase):
    def test_tree_normalization_keeps_compilation_contexts_distinct(self):
        ids = {("shared", "1.0.0"): [("registry+example#shared@1.0.0", None)]}
        result = parity.parse_tree(
            "\nshared v1.0.0|z,a (*)\nshared v1.0.0|b,a\n", ids
        )
        self.assertEqual(result, {"registry+example#shared@1.0.0": {frozenset({"a", "z"}), frozenset({"a", "b"})}})

    def test_ambiguous_identity_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            parity.parse_tree("shared v1.0.0|a", {("shared", "1.0.0"): [("source-a", None), ("source-b", None)]})

    def test_path_disambiguates_package_identity(self):
        ids = {("shared", "1.0.0"): [("path-a", "/a"), ("path-b", "/b")]}
        self.assertEqual(parity.parse_tree("shared v1.0.0 (/b)|a", ids), {"path-b": {frozenset({"a"})}})

    def test_proc_macro_label_is_not_a_package_path(self):
        ids = {("derive", "1.0.0"): [("registry-derive", None)]}
        self.assertEqual(parity.parse_tree("derive v1.0.0 (proc-macro)|", ids), {"registry-derive": {frozenset()}})

    def test_path_proc_macro_identity(self):
        ids = {("derive", "1.0.0"): [("path-a", "/a"), ("path-b", "/b")]}
        self.assertEqual(parity.parse_tree("derive v1.0.0 (proc-macro) (/b)|x", ids), {"path-b": {frozenset({"x"})}})

    def test_missing_and_changed_dependencies_are_rejected(self):
        self.assertEqual(len(parity.compare({"a": {frozenset({"x"})}, "b": {frozenset()}}, {"a": {frozenset({"x", "y"})}})), 2)

    def test_withnav_resolved_features_match_standalone(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root / "Cargo.toml", '[workspace]\nmembers = ["withnav", "assistant", "shared"]\nresolver = "2"\n')
            write(root / "shared/Cargo.toml", '[package]\nname = "shared"\nversion = "1.0.0"\nedition = "2021"\n[features]\nextra = []\n')
            write(root / "shared/src/lib.rs", "")
            for name in ("withnav", "assistant"):
                write(root / name / "Cargo.toml", f'[package]\nname = "{name}"\nversion = "1.0.0"\nedition = "2021"\n[dependencies]\nshared = {{ path = "../shared" }}\n')
                write(root / name / "src/lib.rs", "")
            subprocess.run(["cargo", "generate-lockfile", "--offline", "--manifest-path", str(root / "Cargo.toml")], check=True)
            command = [sys.executable, str(Path(parity.__file__)), "--manifest-path", str(root / "Cargo.toml")]
            clean = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertEqual(clean.returncode, 0, clean.stderr)
            write(root / "assistant/Cargo.toml", '[package]\nname = "assistant"\nversion = "1.0.0"\nedition = "2021"\n[dependencies]\nshared = { path = "../shared", features = ["extra"] }\n')
            drift = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertNotEqual(drift.returncode, 0)
            self.assertIn("/shared#1.0.0", drift.stderr)
            self.assertIn("extra", drift.stderr)

    def test_build_context_does_not_mask_normal_drift(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root / "Cargo.toml", '[workspace]\nmembers = ["withnav", "assistant", "shared"]\nresolver = "2"\n')
            write(root / "shared/Cargo.toml", '[package]\nname = "shared"\nversion = "1.0.0"\nedition = "2021"\n[features]\nextra = []\n')
            write(root / "shared/src/lib.rs", "")
            write(root / "withnav/Cargo.toml", '[package]\nname = "withnav"\nversion = "1.0.0"\nedition = "2021"\n[dependencies]\nshared = { path = "../shared" }\n[build-dependencies]\nshared = { path = "../shared", features = ["extra"] }\n')
            write(root / "withnav/src/lib.rs", "")
            write(root / "assistant/Cargo.toml", '[package]\nname = "assistant"\nversion = "1.0.0"\nedition = "2021"\n[dependencies]\nshared = { path = "../shared" }\n')
            write(root / "assistant/src/lib.rs", "")
            subprocess.run(["cargo", "generate-lockfile", "--offline", "--manifest-path", str(root / "Cargo.toml")], check=True)
            command = [sys.executable, str(Path(parity.__file__)), "--manifest-path", str(root / "Cargo.toml")]
            clean = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertEqual(clean.returncode, 0, clean.stderr)
            metadata = json.loads(parity.cargo("metadata", "--format-version", "1", "--locked", "--manifest-path", str(root / "Cargo.toml")))
            identities = {(p["name"], p["version"]): [(p["id"], str(Path(p["manifest_path"]).parent))] for p in metadata["packages"]}
            tree = ["tree", "--locked", "--manifest-path", str(root / "Cargo.toml"), "-e", "normal,build", "--prefix", "none", "--format", "{p}|{f}"]
            before = parity.parse_tree(parity.cargo(*tree, "-p", "withnav"), identities)
            write(root / "assistant/Cargo.toml", '[package]\nname = "assistant"\nversion = "1.0.0"\nedition = "2021"\n[dependencies]\nshared = { path = "../shared", features = ["extra"] }\n')
            drift = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertNotEqual(drift.returncode, 0)
            self.assertIn("/shared#1.0.0", drift.stderr)
            self.assertIn("standalone=[[], ['extra']], workspace=[['extra']]", drift.stderr)
            after = parity.parse_tree(parity.cargo(*tree, "--workspace"), identities)
            shared = next(key for key in before if "/shared#1.0.0" in key)
            self.assertEqual(set().union(*before[shared]), set().union(*after[shared]))

    def test_dev_context_does_not_mask_normal_drift(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root / "Cargo.toml", '[workspace]\nmembers = ["withnav", "assistant", "shared"]\nresolver = "2"\n')
            write(root / "shared/Cargo.toml", '[package]\nname = "shared"\nversion = "1.0.0"\nedition = "2021"\n[features]\nextra = []\n')
            write(root / "shared/src/lib.rs", "")
            write(root / "withnav/Cargo.toml", '[package]\nname = "withnav"\nversion = "1.0.0"\nedition = "2021"\n[dependencies]\nshared = { path = "../shared" }\n[dev-dependencies]\nshared = { path = "../shared", features = ["extra"] }\n')
            write(root / "withnav/src/lib.rs", "")
            write(root / "assistant/Cargo.toml", '[package]\nname = "assistant"\nversion = "1.0.0"\nedition = "2021"\n[dependencies]\nshared = { path = "../shared" }\n')
            write(root / "assistant/src/lib.rs", "")
            subprocess.run(["cargo", "generate-lockfile", "--offline", "--manifest-path", str(root / "Cargo.toml")], check=True)
            command = [sys.executable, str(Path(parity.__file__)), "--manifest-path", str(root / "Cargo.toml")]
            clean = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertEqual(clean.returncode, 0, clean.stderr)
            write(root / "assistant/Cargo.toml", '[package]\nname = "assistant"\nversion = "1.0.0"\nedition = "2021"\n[dependencies]\nshared = { path = "../shared", features = ["extra"] }\n')
            drift = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertNotEqual(drift.returncode, 0)
            self.assertIn("normal,build:", drift.stderr)
            self.assertIn("/shared#1.0.0", drift.stderr)
            self.assertNotIn("normal,build,dev:", drift.stderr)

    def test_engine_sql_types_are_private_to_store(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root / "Cargo.toml", '[package]\nname = "sql-privacy-fixture"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\nrusqlite = "0.42"\n')
            write(root / "clippy.toml", (parity.ROOT / "crates/assistant-engine/clippy.toml").read_text(encoding="utf-8"))
            lib = root / "src/lib.rs"
            write(lib, '#[allow(clippy::disallowed_types)]\nmod store {\n    pub fn opens() -> bool { rusqlite::Connection::open_in_memory().is_ok() }\n}\npub fn run() -> bool { store::opens() }\n')
            command = ["cargo", "clippy", "--offline", "--manifest-path", str(root / "Cargo.toml"), "--", "-D", "warnings"]
            clean = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertEqual(clean.returncode, 0, clean.stderr)
            write(lib, lib.read_text(encoding="utf-8") + '\npub fn leak(_: &rusqlite::Transaction<\'_>) {}\n')
            leak = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertNotEqual(leak.returncode, 0)
            self.assertIn("clippy::disallowed_types", leak.stderr)
            self.assertIn("Transaction", leak.stderr)
            write(lib, '#[allow(clippy::disallowed_types, clippy::disallowed_macros)]\nmod store {\n    pub fn opens() -> bool { let _ = rusqlite::params![1]; rusqlite::Connection::open_in_memory().is_ok() }\n}\npub fn run() -> bool { store::opens() }\n')
            allowed = subprocess.run(command, text=True, capture_output=True, check=False)
            self.assertEqual(allowed.returncode, 0, allowed.stderr)
            for name, code, lint in (
                ("Result", "pub fn leak() -> rusqlite::Result<()> { Ok(()) }", "disallowed_types"),
                ("ToSql", "pub fn leak(_: &dyn rusqlite::ToSql) {}", "disallowed_types"),
                ("OptionalExtension", "pub fn leak<T: rusqlite::OptionalExtension<()>>(_: T) {}", "disallowed_types"),
                ("OpenFlags", "pub fn leak(_: rusqlite::OpenFlags) {}", "disallowed_types"),
                ("TransactionBehavior", "pub fn leak(_: rusqlite::TransactionBehavior) {}", "disallowed_types"),
                ("ToSqlOutput", "pub fn leak(_: rusqlite::types::ToSqlOutput<'_>) {}", "disallowed_types"),
                ("sqlite3", "pub fn leak(_: *mut rusqlite::ffi::sqlite3) {}", "disallowed_types"),
                ("params", 'pub fn leak() { let _ = rusqlite::params![1]; }', "disallowed_macros"),
                ("named_params", 'pub fn leak() { let _ = rusqlite::named_params! { \":x\": 1 }; }', "disallowed_macros"),
            ):
                with self.subTest(name=name):
                    write(lib, code + "\n")
                    leak = subprocess.run(command, text=True, capture_output=True, check=False)
                    self.assertNotEqual(leak.returncode, 0, name)
                    self.assertIn(f"clippy::{lint}", leak.stderr)


if __name__ == "__main__":
    unittest.main()
