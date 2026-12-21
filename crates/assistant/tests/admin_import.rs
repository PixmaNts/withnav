//! The administration document against the real shapes this machine uses: a home whose `models.json`
//! is a copy of a working catalogue (a proxy connection with slashed model ids, effort variants and a
//! decision model) must import it, materialise it back, and keep every alias and every field the
//! runtime reads. Nothing here touches the served home: the copy is made in a temporary directory,
//! and the credential is a fixed fake that only the temporary `auth.json` holds.

use std::collections::BTreeMap;
use std::path::PathBuf;

use assistant::AssistantDirs;
use assistant::admin::HostAdmin;
use assistant::personas::Roster;
use assistant_engine::{AdminWrite, Engine, ImportOutcome};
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
        "agents": {"assistant": {"model": "omniroute/combo/deepseek-v4-flash", "variant": "high"}},
        "layers": {"instinct": {"model": "omniroute/openrouter/typesafe/jev-1.14"}},
        "default_agent": "assistant",
        "tui": {"theme": "dark"},
        "permissions": {"review": "on"}
    })
}

/// A home holding those files, with the engine and its administration environment open.
fn home() -> (tempfile::TempDir, AssistantDirs, Engine) {
    let root = tempfile::tempdir().unwrap();
    let dirs = AssistantDirs::under(root.path()).unwrap();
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
    engine.set_personas(["coordinator", "budget"]);
    engine.set_admin_environment(std::sync::Arc::new(HostAdmin::new(
        dirs.config_dir.clone(),
        dirs.models_path(),
        dirs.personas_dir.clone(),
        Roster::load(&dirs.personas_dir).unwrap(),
        BTreeMap::new(),
    )));
    (root, dirs, engine)
}

fn written(path: PathBuf) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

// Given a home holding a working catalogue and a shared config.json
// When its first import runs
// Then every connection, every alias and every field the runtime reads is in the document, the
//   decision model is typed as such, and the files the runtime parses read back the same
#[tokio::test]
async fn a_working_catalogue_is_imported_and_materialised_back_unchanged() {
    let (_root, dirs, engine) = home();
    assert_eq!(
        engine.import_admin_documents().await.unwrap(),
        ImportOutcome::Imported(1)
    );
    let state = engine.admin_state().unwrap();
    assert_eq!(state.providers.len(), 1);
    assert_eq!(state.providers[0].id, "omniroute");
    assert_eq!(
        state.providers[0].catalog_format.as_deref(),
        Some("omniroute")
    );
    assert_eq!(
        state
            .models
            .iter()
            .map(|model| model.alias.as_str())
            .collect::<Vec<_>>(),
        [
            "omniroute/combo/claude-opus-5-5",
            "omniroute/combo/deepseek-v4-flash",
            "omniroute/openrouter/typesafe/jev-1.14"
        ]
    );
    let flash = state
        .models
        .iter()
        .find(|model| model.alias == "omniroute/combo/deepseek-v4-flash")
        .unwrap();
    assert_eq!(flash.variants.keys().collect::<Vec<_>>(), ["high", "low"]);
    assert_eq!(flash.default_variant.as_deref(), Some("high"));
    assert_eq!(flash.context_window, Some(1_000_000));
    assert_eq!(flash.max_output_tokens, Some(128_000));
    assert!(flash.supports_tools);
    assert_eq!(
        state
            .models
            .iter()
            .find(|model| model.alias.ends_with("jev-1.14"))
            .unwrap()
            .api,
        "systemone"
    );
    assert_eq!(state.agents[0].variant.as_deref(), Some("high"));
    assert_eq!(state.layers[0].role, "instinct");
    assert!(
        state.files_in_sync,
        "the import leaves the files as they were"
    );

    // The runtime's own parser accepts what the import produced, and reading it back yields the
    // same document: nothing the runtime read was lost, and no field changed meaning.
    let back = written(dirs.models_path());
    let assistant_core::admin::Checked::Ok(reread) =
        assistant_core::admin::Catalogue::from_runtime_file(back)
    else {
        panic!("the materialised catalogue is not readable");
    };
    let stored = assistant_core::admin::Catalogue::from_runtime_file(catalogue()).accepted();
    assert_eq!(
        serde_json::to_value(&reread).unwrap(),
        serde_json::to_value(stored.unwrap()).unwrap(),
        "nothing the runtime read was lost or reshaped"
    );
    assert_eq!(
        written(dirs.models_path())["models"]["omniroute/combo/deepseek-v4-flash"]["variants"]["high"]
            ["reasoning_effort"],
        json!("high"),
        "an effort variant survives the round trip"
    );
    let settings = written(dirs.config_dir.join("config.json"));
    assert_eq!(settings["tui"]["theme"], json!("dark"));
    assert_eq!(settings["permissions"]["review"], json!("on"));
    assert_eq!(settings["agents"]["assistant"]["variant"], json!("high"));
}

// Given an imported home
// When the owner adds a model and saves, then restarts the engine
// Then the new alias is in the runtime's file, the old ones are untouched, and the document
//   survives the restart without being imported again
#[tokio::test]
async fn an_added_model_survives_a_restart() {
    let (root, dirs, engine) = home();
    engine.import_admin_documents().await.unwrap();
    let state = engine.admin_state().unwrap();
    let mut document = catalogue_with_document(&engine);
    document["models"].as_array_mut().unwrap().push(json!({
        "provider": "omniroute", "model": "combo/gpt-6-astra", "api": "chat",
        "context_window": 1050000, "supports_tools": true
    }));
    let AdminWrite::Applied(state_after) = engine
        .write_catalogue(
            state.revision,
            document,
            assistant_engine::CatalogueConsent::default(),
        )
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    assert_eq!(state_after.models.len(), 4);
    let file = written(dirs.models_path());
    assert_eq!(
        file["models"]["omniroute/combo/gpt-6-astra"]["context_window"],
        json!(1_050_000)
    );
    assert_eq!(
        file["models"]["omniroute/combo/claude-opus-5-5"]["supports_tools"],
        json!(true)
    );
    engine.close();

    // A new process over the same home: the document is the source of truth, so no second import.
    let reopened = Engine::open(dirs.engine_db()).unwrap();
    reopened.set_admin_environment(std::sync::Arc::new(HostAdmin::new(
        dirs.config_dir.clone(),
        dirs.models_path(),
        dirs.personas_dir.clone(),
        Roster::load(&dirs.personas_dir).unwrap(),
        BTreeMap::new(),
    )));
    assert_eq!(
        reopened.import_admin_documents().await.unwrap(),
        ImportOutcome::AlreadyHeld
    );
    let state = reopened.admin_state().unwrap();
    assert_eq!(state.models.len(), 4);
    assert!(
        state
            .models
            .iter()
            .any(|model| model.alias == "omniroute/combo/gpt-6-astra")
    );
    assert!(state.files_in_sync);
    drop(root);
}

/// The stored document as the screen would read it, so a test edits what the owner sees.
fn catalogue_with_document(engine: &Engine) -> Value {
    let state = engine.admin_state().unwrap();
    let mut providers = serde_json::Map::new();
    for provider in &state.providers {
        let mut entry = serde_json::Map::new();
        entry.insert("base_url".into(), json!(provider.base_url));
        if let Some(env) = &provider.api_key_env {
            entry.insert("api_key_env".into(), json!(env));
        }
        entry.insert(
            "connect_timeout_ms".into(),
            json!(provider.connect_timeout_ms),
        );
        entry.insert(
            "request_timeout_ms".into(),
            json!(provider.request_timeout_ms),
        );
        if let Some(format) = &provider.catalog_format {
            entry.insert("catalog_format".into(), json!(format));
        }
        entry.insert("enabled".into(), json!(provider.enabled));
        if let Some(label) = &provider.label {
            entry.insert("label".into(), json!(label));
        }
        providers.insert(provider.id.clone(), Value::Object(entry));
    }
    let models: Vec<Value> = state
        .models
        .iter()
        .map(|model| {
            json!({
                "provider": model.provider, "model": model.model, "api": model.api,
                "context_window": model.context_window, "max_output_tokens": model.max_output_tokens,
                "supports_tools": model.supports_tools, "enabled": model.enabled
            })
        })
        .collect();
    json!({"version": 1, "providers": providers, "models": models})
}

// Given an imported home
// When the owner edits the runtime's file by hand and the screen reads the state
// Then the divergence is reported, and the next accepted write restores the document's bytes
#[tokio::test]
async fn a_hand_edit_is_reported_and_replaced_by_the_next_write() {
    let (_root, dirs, engine) = home();
    engine.import_admin_documents().await.unwrap();
    let edited = json!({"providers": {}, "models": {}});
    std::fs::write(
        dirs.models_path(),
        serde_json::to_vec_pretty(&edited).unwrap(),
    )
    .unwrap();
    let state = engine.admin_state().unwrap();
    assert!(!state.files_in_sync, "a hand edit is visible, never silent");
    assert_eq!(
        state.models.len(),
        3,
        "the document, not the file, is what the screen shows"
    );
    let AdminWrite::Applied(_) = engine
        .write_catalogue(
            state.revision,
            catalogue_with_document(&engine),
            assistant_engine::CatalogueConsent::default(),
        )
        .await
        .unwrap()
    else {
        panic!("refused");
    };
    let assistant_core::admin::Checked::Ok(restored) =
        assistant_core::admin::Catalogue::from_runtime_file(written(dirs.models_path()))
    else {
        panic!("the restored catalogue is not readable");
    };
    assert_eq!(restored.models.len(), 3);
    assert!(
        restored
            .models
            .iter()
            .any(|model| model.alias() == "omniroute/combo/deepseek-v4-flash")
    );
    assert!(engine.admin_state().unwrap().files_in_sync);
}
