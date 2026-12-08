#![cfg(all(feature = "test-support", assistant_test_support))]

use assistant_engine::test_support::definition_loader::DefinitionFixtures;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

#[test]
fn external_tests_install_fixtures_explicitly() {
    let mut fixtures = DefinitionFixtures::default();
    assert!(fixtures.get("unapproved").is_none());
    let value = serde_json::json!({"kind": "workflow", "id": "unapproved"});
    fixtures.install("unapproved", value.clone());
    assert_eq!(fixtures.get("unapproved"), Some(&value));
}

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "assistant-definition-boundary-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create fixture: {error}"),
            }
        }
    }

    fn check(&self, profile: &str, release_debug_assertions: bool) -> Output {
        let mut command = Command::new(env!("CARGO"));
        command
            .arg("check")
            .arg("--offline")
            .arg("--manifest-path")
            .arg(self.0.join("Cargo.toml"))
            .env("CARGO_TARGET_DIR", self.0.join("target"))
            .env("CARGO_PROFILE_DEV_DEBUG_ASSERTIONS", "true")
            .env("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", "false")
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS");
        command.arg("--profile").arg(profile);
        if release_debug_assertions {
            command.env("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", "true");
        }
        command.output().expect("run cargo check")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn release_cannot_install_unapproved_definition() {
    let fixture = Fixture::new();
    fs::create_dir(fixture.0.join("src")).unwrap();
    let engine = serde_json::to_string(env!("CARGO_MANIFEST_DIR")).unwrap();
    fs::write(
        fixture.0.join("Cargo.toml"),
        format!(
            "[package]\nname = \"definition-boundary\"\nversion = \"0.0.0\"\nedition = \"2024\"\n[workspace]\n[profile.release-debug]\ninherits = \"release\"\ndebug-assertions = true\n[profile.dev-opt]\ninherits = \"dev\"\nopt-level = 3\n[dependencies]\nassistant-engine = {{ path = {engine}, features = [\"test-support\"] }}\n"
        ),
    )
    .unwrap();
    fs::write(
        fixture.0.join("src/main.rs"),
        "fn main() { let _ = assistant_engine::test_support::definition_loader::DefinitionFixtures::default(); }\n",
    )
    .unwrap();

    let debug = fixture.check("dev", false);
    assert!(
        debug.status.success(),
        "debug fixture failed: {}",
        String::from_utf8_lossy(&debug.stderr)
    );
    for (profile, override_assertions) in [
        ("release", false),
        ("release", true),
        ("release-debug", false),
    ] {
        let release = fixture.check(profile, override_assertions);
        let diagnostic = String::from_utf8_lossy(&release.stderr);
        assert!(
            !release.status.success(),
            "{profile} fixture unexpectedly compiled"
        );
        assert!(
            diagnostic.contains("E0433") && diagnostic.contains("test_support"),
            "unexpected failure: {diagnostic}"
        );
    }
    // The family, not optimization level or actual test use, controls the cfg.
    let dev_opt = fixture.check("dev-opt", false);
    assert!(
        dev_opt.status.success(),
        "dev-derived profile: {}",
        String::from_utf8_lossy(&dev_opt.stderr)
    );
}
