//! This crate is shared by WithNav and the assistant, so it must keep WithNav independent of the
//! assistant and must not change the crates WithNav is built with:
//! - it depends on no product crate (neither `withnav` nor an `assistant*` crate), only on the
//!   harness and the wire contract among the workspace members;
//! - it declares no features, and asks no dependency for a feature `withnav` does not already
//!   enable, so a product depending on it unifies no new feature into WithNav's dependencies.

use std::collections::BTreeSet;
use std::path::Path;

use toml::Value;

fn manifest(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).expect("a manifest");
    toml::from_str(&text).expect("valid TOML")
}

fn root() -> Value {
    manifest(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml"))
}

fn own() -> Value {
    manifest(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
}

/// The features a dependency entry asks for, workspace inheritance included.
fn features(entry: &Value, name: &str, root: &Value) -> BTreeSet<String> {
    let listed = |value: &Value| -> BTreeSet<String> {
        value
            .get("features")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|f| f.as_str().expect("a feature name").to_owned())
            .collect()
    };
    let mut all = listed(entry);
    if entry.get("workspace").and_then(Value::as_bool) == Some(true) {
        all.extend(listed(&root["workspace"]["dependencies"][name]));
    }
    all
}

fn default_features(entry: &Value) -> bool {
    entry
        .get("default-features")
        .and_then(Value::as_bool)
        .unwrap_or(true)
}

#[test]
fn depends_on_no_product_and_only_on_the_harness_and_the_wire_contract() {
    let own = own();
    for table in ["dependencies", "build-dependencies", "dev-dependencies"] {
        let Some(deps) = own.get(table).and_then(Value::as_table) else {
            continue;
        };
        for (name, entry) in deps {
            assert!(
                name != "withnav" && !name.starts_with("assistant"),
                "{table}: {name} is a product crate"
            );
            if entry.get("path").is_some() {
                assert!(
                    ["withnav-harness", "withnav-client-api"].contains(&name.as_str()),
                    "{table}: {name} is a workspace member other than the harness or the wire contract"
                );
            }
        }
    }
}

#[test]
fn adds_no_feature_withnav_does_not_already_build_with() {
    let own = own();
    let root = root();
    assert!(own.get("features").is_none(), "the crate declares features");
    let withnav = root["dependencies"]
        .as_table()
        .expect("withnav's dependencies");
    for (name, entry) in own["dependencies"].as_table().expect("dependencies") {
        if entry.get("path").is_some() {
            continue;
        }
        let theirs = withnav
            .get(name)
            .unwrap_or_else(|| panic!("{name} is not a dependency of withnav"));
        let wanted = features(entry, name, &root);
        let enabled = features(theirs, name, &root);
        assert!(
            wanted.is_subset(&enabled),
            "{name}: {wanted:?} is not within withnav's {enabled:?}"
        );
        assert!(
            !default_features(entry) || default_features(theirs),
            "{name}: default features that withnav turns off"
        );
    }
}
