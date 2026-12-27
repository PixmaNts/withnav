//! Saves what a test home's model files hold, as the Administration screen's two saves would.

use std::path::Path;

use assistant_engine::{AdminWrite, CatalogueConsent, Engine};
use serde_json::{Map, Value, json};

pub async fn save_files(engine: &Engine, config_dir: &Path) {
    let read = |name: &str| -> Value {
        serde_json::from_slice(&std::fs::read(config_dir.join(name)).unwrap()).unwrap()
    };
    let models = read("models.json");
    let config = read("config.json");
    let catalogue = json!({
        "providers": models["providers"],
        "models": models["models"].as_object().unwrap().values().collect::<Vec<_>>(),
    });
    let roles = |key: &str| -> Map<String, Value> {
        let entries = config[key].as_object().into_iter().flatten();
        entries
            .map(|(role, value)| match value.as_str() {
                Some(model) => (role.clone(), json!({"model": model})),
                None => (role.clone(), value.clone()),
            })
            .collect()
    };
    let mut assignments = json!({"agents": roles("agents"), "layers": roles("layers")});
    if let Some(agent) = config["default_agent"].as_str() {
        assignments["default_agent"] = json!(agent);
    }
    let revision = engine.admin_state().unwrap().revision;
    let saved = engine
        .write_catalogue(revision, catalogue, CatalogueConsent::REDIRECT)
        .await
        .unwrap();
    assert!(matches!(saved, AdminWrite::Applied(_)), "{saved:?}");
    let saved = engine
        .write_assignments(revision + 1, assignments)
        .await
        .unwrap();
    assert!(matches!(saved, AdminWrite::Applied(_)), "{saved:?}");
}
