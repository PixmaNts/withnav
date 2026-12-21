//! Project-scoped permission rules follow the home when a backup is restored into a new home.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use assistant::AssistantDirs;
use serde_json::{Value, json};
use withnav_harness::permission::rules::{Effect, RuleFilter, RuleOrigin, RuleScope};
use withnav_harness::permission::store::PermissionStore;

const BIN: &str = env!("CARGO_BIN_EXE_assistant");

fn backup(home: &Path, target: &Path) -> Output {
    Command::new(BIN)
        .arg("--home")
        .arg(home)
        .arg("backup")
        .arg(target)
        .env_remove("ASSISTANT_HOME")
        .output()
        .unwrap()
}

fn restore(backup_dir: &Path, home: &Path) -> Output {
    Command::new(BIN)
        .arg("restore")
        .arg(backup_dir)
        .arg("--home")
        .arg(home)
        .env_remove("ASSISTANT_HOME")
        .output()
        .unwrap()
}

// Given a home with a project rule for the Shopper's workspace, a project rule whose workspace
//   lies outside the old home, and a global rule
// When the home is backed up and restored into a new home
// Then the manifest records the old home and persona roots, the Shopper rule follows the new
//   home and still matches a lookup for the new Shopper workspace, the outside and global rules
//   are unchanged, and the restore output reports the rewritten and unchanged counts
#[test]
fn restore_rewrites_project_rules_for_the_new_home() {
    let root = tempfile::tempdir().unwrap();
    let source_home = root.path().join("source-home");
    let dirs = AssistantDirs::under(&source_home).unwrap();
    dirs.create().unwrap();
    let shopper_workspace = dirs.persona_roots.join("shopper");
    fs::create_dir_all(&shopper_workspace).unwrap();
    fs::write(shopper_workspace.join("notes.txt"), "shopper").unwrap();
    let outside_workspace = root.path().join("outside-workspace");
    fs::create_dir_all(&outside_workspace).unwrap();

    let source_rules = {
        let store = PermissionStore::open(&dirs.data_dir).unwrap();
        store
            .add(
                "bash",
                "echo shopper",
                Effect::Allow,
                RuleScope::Project(shopper_workspace.clone()),
                RuleOrigin::Manual,
            )
            .unwrap();
        store
            .add(
                "bash",
                "echo outside",
                Effect::Allow,
                RuleScope::Project(outside_workspace.clone()),
                RuleOrigin::Manual,
            )
            .unwrap();
        store
            .add(
                "write",
                "*.tmp",
                Effect::Ask,
                RuleScope::Global,
                RuleOrigin::Manual,
            )
            .unwrap();
        store
            .list(&RuleFilter {
                include_revoked: true,
                scope: None,
            })
            .unwrap()
    };

    let backup_dir = root.path().join("backup");
    let output = backup(&source_home, &backup_dir);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let manifest: Value =
        serde_json::from_slice(&fs::read(backup_dir.join("manifest.json")).unwrap()).unwrap();
    assert_eq!(
        manifest["source_home"],
        json!(fs::canonicalize(&source_home).unwrap())
    );
    assert_eq!(
        manifest["persona_roots"],
        json!(fs::canonicalize(&dirs.persona_roots).unwrap())
    );

    let restored_home = root.path().join("restored-home");
    let output = restore(&backup_dir, &restored_home);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("rewrote 1"), "{stdout}");
    assert!(stdout.contains("left 1"), "{stdout}");

    let new_shopper = AssistantDirs::under(&restored_home)
        .unwrap()
        .persona_roots
        .join("shopper");
    assert!(new_shopper.is_dir());
    let restored_store = PermissionStore::open(restored_home.join("data")).unwrap();
    let matched = restored_store
        .matching("bash", "echo shopper", &new_shopper, "shopper")
        .unwrap()
        .expect("the rewritten project rule matches the new Shopper workspace");
    let new_shopper = fs::canonicalize(&new_shopper).unwrap();
    assert_eq!(matched.scope, RuleScope::Project(new_shopper.clone()));

    let mut before = source_rules;
    before.sort_by_key(|rule| rule.id);
    let mut after = restored_store
        .list(&RuleFilter {
            include_revoked: true,
            scope: None,
        })
        .unwrap();
    after.sort_by_key(|rule| rule.id);
    assert_eq!(after.len(), before.len());
    for (old, new) in before.into_iter().zip(after.iter().cloned()) {
        let expected_scope = if old.action == "bash" && old.resource == "echo shopper" {
            RuleScope::Project(new_shopper.clone())
        } else {
            old.scope.clone()
        };
        assert_eq!(new.id, old.id);
        assert_eq!(new.action, old.action);
        assert_eq!(new.resource, old.resource);
        assert_eq!(new.effect, old.effect);
        assert_eq!(new.origin, old.origin);
        assert_eq!(new.created_at, old.created_at);
        assert_eq!(new.revoked_at, old.revoked_at);
        assert_eq!(new.scope, expected_scope, "{} {}", old.action, old.resource);
    }
    let outside = after
        .iter()
        .find(|rule| rule.action == "bash" && rule.resource == "echo outside")
        .unwrap();
    assert_eq!(
        outside.scope,
        RuleScope::Project(fs::canonicalize(&outside_workspace).unwrap())
    );
    let global = after
        .iter()
        .find(|rule| rule.action == "write" && rule.resource == "*.tmp")
        .unwrap();
    assert_eq!(global.scope, RuleScope::Global);
}
