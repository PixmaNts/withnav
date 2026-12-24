#![cfg(all(feature = "test-support", assistant_test_support))]

use assistant_engine::test_support::definition_loader::DefinitionFixtures;
use std::process::Command;

#[test]
fn external_tests_install_fixtures_explicitly() {
    let mut fixtures = DefinitionFixtures::default();
    assert!(fixtures.get("unapproved").is_none());
    let value = serde_json::json!({"kind": "workflow", "id": "unapproved"});
    fixtures.install("unapproved", value.clone());
    assert_eq!(fixtures.get("unapproved"), Some(&value));
}

// Given the crate's own build script and the condition its library puts on `test_support`
// When a small package using both is checked with the feature, under each family of profiles
// Then only those that inherit dev hold the module, whatever their assertions or optimization
#[test]
fn release_cannot_install_unapproved_definition() {
    // The engine itself is not compiled here: five builds of it and of all it depends on took
    // three to five minutes, a third of the whole suite (measured on 2026-12-24).
    let library = include_str!("../src/lib.rs");
    let (before, _) = library
        .split_once("#[doc(hidden)]\npub mod test_support;")
        .expect("the library declares test_support");
    let condition = before.trim_end().lines().last().unwrap();
    assert!(condition.starts_with("#[cfg("), "{condition}");

    let fixture = tempfile::tempdir().unwrap();
    let write = |name: &str, text: &str| std::fs::write(fixture.path().join(name), text).unwrap();
    std::fs::create_dir(fixture.path().join("src")).unwrap();
    write("build.rs", include_str!("../build.rs"));
    write(
        "Cargo.toml",
        "[package]\nname = \"definition-boundary\"\nversion = \"0.0.0\"\nedition = \"2024\"\n\
         [workspace]\n[features]\ntest-support = []\n\
         [profile.release-debug]\ninherits = \"release\"\ndebug-assertions = true\n\
         [profile.dev-opt]\ninherits = \"dev\"\nopt-level = 3\n",
    );
    write(
        "src/main.rs",
        &format!(
            "{condition}\nmod test_support {{ pub fn install() {{}} }}\n\
             fn main() {{ test_support::install() }}\n"
        ),
    );
    let check = |profile: &str, features: &[&str], release_assertions: &str| {
        let output = Command::new(env!("CARGO"))
            .current_dir(fixture.path())
            .args(["check", "--offline", "--profile", profile])
            .args(features)
            .env("CARGO_TARGET_DIR", fixture.path().join("target"))
            .env("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", release_assertions)
            .env_remove("RUSTFLAGS")
            .env_remove("CARGO_ENCODED_RUSTFLAGS")
            .output()
            .expect("run cargo check");
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let feature = ["--features", "test-support"];
    for profile in ["dev", "dev-opt"] {
        let (held, said) = check(profile, &feature, "false");
        assert!(held, "{profile}: {said}");
    }
    for (profile, features, assertions) in [
        ("release", &feature[..], "false"),
        ("release", &feature[..], "true"),
        ("release-debug", &feature[..], "false"),
        ("dev", &[][..], "false"),
    ] {
        let (held, said) = check(profile, features, assertions);
        assert!(!held, "{profile} holds the module");
        assert!(
            said.contains("E0433") && said.contains("test_support"),
            "{said}"
        );
    }
}
