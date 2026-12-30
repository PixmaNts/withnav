//! The administration against the real shapes this machine uses: a catalogue with a proxy
//! connection, slashed model ids, effort variants and a decision model must be read from the files,
//! written back, and keep every alias and every field the runtime reads. Nothing here touches the
//! served home.

use std::path::PathBuf;

use bosco::BoscoDirs;
use bosco::admin::{AdminError, HostAdmin};
use bosco_engine::Engine;
use serde_json::{Value, json};

/// A catalogue shaped like the one this machine runs on: one proxy connection, ids with slashes,
/// declared effort variants, a SystemOne decision model and a model bounded in tokens.
fn catalogue() -> Value {
    json!({
        "providers": {
            "omniroute": {
                "base_url": "https://omniroute.example/v1",
                "api_key_env": "ADMIN_IMPORT_TEST_KEY",
                "catalog_format": "omniroute"
            }
        },
        "models": {
            "omniroute/combo/deepseek-v4-flash": {
                "provider": "omniroute", "model": "combo/deepseek-v4-flash", "api": "chat",
                "context_window": 1000000, "max_output_tokens": 128000, "supports_tools": true,
                "variants": {"high": {"reasoning_effort": "high"}, "low": {"reasoning_effort": "low"}},
                "default_variant": "high"
            },
            "omniroute/combo/claude-opus-5-5": {
                "provider": "omniroute", "model": "combo/claude-opus-5-5", "api": "chat",
                "context_window": 1000000, "max_output_tokens": 128000, "supports_tools": true
            },
            "omniroute/openrouter/typesafe/jev-1.14": {
                "provider": "omniroute", "model": "openrouter/typesafe/jev-1.14", "api": "systemone"
            }
        }
    })
}

fn assignments() -> Value {
    json!({
        "agents": {"bosco": {"model": "omniroute/combo/deepseek-v4-flash", "variant": "high"}},
        "layers": {"instinct": {"model": "omniroute/openrouter/typesafe/jev-1.14"}},
        "default_agent": "bosco",
        "tui": {"theme": "dark"},
        "permissions": {"review": "on"}
    })
}

/// A home holding those files, with its administration.
fn home() -> (tempfile::TempDir, BoscoDirs, HostAdmin) {
    let root = tempfile::tempdir().unwrap();
    let dirs = BoscoDirs::under(root.path()).unwrap();
    dirs.create().unwrap();
    std::fs::write(
        dirs.models_path(),
        serde_json::to_vec_pretty(&catalogue()).unwrap(),
    )
    .unwrap();
    std::fs::write(
        dirs.config_dir.join("config.json"),
        serde_json::to_vec_pretty(&assignments()).unwrap(),
    )
    .unwrap();
    let engine = Engine::open(dirs.engine_db()).unwrap();
    let admin = HostAdmin::new(engine, dirs.clone());
    (root, dirs, admin)
}

fn written(path: PathBuf) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

// Given a working catalogue and a shared config.json
// When the state is read and written back as it is
// Then every connection, every alias and every field the runtime reads is there, the decision model
//   is typed as such, and the other keys of config.json are kept
#[test]
fn a_working_catalogue_is_read_and_written_back_unchanged() {
    let (_root, dirs, admin) = home();
    let state = admin.state().unwrap();
    let aliases: Vec<_> = state.catalogue.models.iter().map(|m| m.alias()).collect();
    assert_eq!(
        aliases,
        [
            "omniroute/combo/claude-opus-5-5",
            "omniroute/combo/deepseek-v4-flash",
            "omniroute/openrouter/typesafe/jev-1.14"
        ]
    );
    assert_eq!(
        state.assignments.agents["bosco"].variant.as_deref(),
        Some("high")
    );

    let state = admin
        .write_catalogue(&state.revision, state.catalogue.clone(), false)
        .unwrap();
    admin
        .write_assignments(&state.revision, state.assignments.clone())
        .unwrap();

    let back = written(dirs.models_path());
    for (alias, entry) in catalogue()["models"].as_object().unwrap() {
        for (field, value) in entry.as_object().unwrap() {
            assert_eq!(&back["models"][alias][field], value, "{alias} {field}");
        }
    }
    let settings = written(dirs.config_dir.join("config.json"));
    assert_eq!(settings["tui"]["theme"], json!("dark"));
    assert_eq!(settings["permissions"]["review"], json!("on"));
    assert_eq!(settings["agents"]["bosco"]["variant"], json!("high"));
}

// Given a state read
// When a file is edited by hand, then a write names the revision read
// Then the write is refused and the edit stays; the state shows it
#[test]
fn a_change_made_elsewhere_is_told_instead_of_overwritten() {
    let (_root, dirs, admin) = home();
    let state = admin.state().unwrap();
    let mut edited = catalogue();
    edited["models"]["omniroute/combo/claude-opus-5-5"]["context_window"] = json!(200_000);
    std::fs::write(dirs.models_path(), edited.to_string()).unwrap();

    let refused = admin.write_catalogue(&state.revision, state.catalogue, false);

    assert!(matches!(refused, Err(AdminError::Stale)), "{refused:?}");
    assert_eq!(written(dirs.models_path()), edited);
    let fresh = admin.state().unwrap();
    assert_eq!(fresh.catalogue.models[0].context_window, Some(200_000));
}

// Given a catalogue read
// When a model is added and written
// Then the new alias reaches the runtime's file
#[test]
fn an_added_model_reaches_the_runtimes_file() {
    let (_root, dirs, admin) = home();
    let state = admin.state().unwrap();
    let mut document = state.catalogue;
    let added = json!({"provider": "omniroute", "model": "combo/gpt-6-astra",
                       "context_window": 1050000, "supports_tools": true});
    document.models.push(serde_json::from_value(added).unwrap());
    admin
        .write_catalogue(&state.revision, document, false)
        .unwrap();

    let file = written(dirs.models_path());
    assert_eq!(
        file["models"]["omniroute/combo/gpt-6-astra"]["context_window"],
        json!(1_050_000)
    );
}

// Given a `models.json` broken by hand where a header's secret stands
// When the state is read
// Then the refusal names the file and the place, never what the file holds
#[test]
fn a_file_that_cannot_be_understood_is_named_without_its_content() {
    let (_root, dirs, admin) = home();
    let broken = r#"{"providers": {"p": {"base_url": "http://p/v1", "headers": "Bearer s3cret"}}, "models": {}}"#;
    std::fs::write(dirs.models_path(), broken).unwrap();

    let Err(AdminError::Unreadable(message)) = admin.state() else {
        panic!("a broken file was read");
    };

    assert!(message.contains("models.json"), "{message}");
    assert!(!message.contains("s3cret"), "{message}");
}
