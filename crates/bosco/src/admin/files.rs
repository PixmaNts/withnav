//! The documents on disk: the catalogue and the workflow decision model in `models.json`, the role
//! assignments in the keys of `config.json` Bosco owns.
//!
//! The session runtime reads `providers` and `models` of `models.json` and ignores every other
//! field, so what is switched off stays in the file, under `off`, where the runtime never looks.

use std::collections::BTreeMap;
use std::path::Path;

use bosco_core::admin::{Assignments, Catalogue, Model, Provider};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::BoscoDirs;

/// The keys of `config.json` Bosco owns: everything else in the file belongs to another
/// client and is written back untouched.
pub(super) const OWNED_KEYS: [&str; 3] = ["default_agent", "agents", "layers"];

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(super) struct Documents {
    pub(super) catalogue: Catalogue,
    pub(super) assignments: Assignments,
}

impl Documents {
    /// What a write names: the fingerprint of what the files say, whatever their layout.
    pub(super) fn revision(&self) -> String {
        let said = serde_json::to_vec(self).unwrap_or_default();
        crate::settings::revision_of(Some(&said), None)
    }
}

#[derive(Default, Deserialize, Serialize)]
struct Section {
    #[serde(default)]
    providers: BTreeMap<String, Provider>,
    /// By alias, as the runtime names them.
    #[serde(default)]
    models: BTreeMap<String, Model>,
}

#[derive(Default, Deserialize, Serialize)]
struct ModelsFile {
    #[serde(flatten)]
    on: Section,
    #[serde(default)]
    off: Section,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workflow_decision: Option<String>,
}

impl ModelsFile {
    fn of(documents: &Documents) -> Self {
        let catalogue = &documents.catalogue;
        let mut file = Self {
            workflow_decision: documents.assignments.workflow_decision.clone(),
            ..Self::default()
        };
        for (name, provider) in &catalogue.providers {
            let section = if provider.enabled {
                &mut file.on
            } else {
                &mut file.off
            };
            section.providers.insert(name.clone(), provider.clone());
        }
        for model in &catalogue.models {
            let section = if catalogue.serves(model) {
                &mut file.on
            } else {
                &mut file.off
            };
            section.models.insert(model.alias(), model.clone());
        }
        file
    }

    fn catalogue(self) -> Catalogue {
        let mut providers = self.on.providers;
        providers.extend(self.off.providers);
        let mut models = self.on.models;
        models.extend(self.off.models);
        Catalogue {
            providers,
            models: models.into_values().collect(),
        }
    }
}

/// A file as a document; `None` when it does not exist.
fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{} cannot be read: {error}", path.display())),
    };
    // The place only: the parser's own words may quote a header's secret value.
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
        let (line, column) = (error.line(), error.column());
        format!(
            "{} cannot be understood at line {line}, column {column}",
            path.display()
        )
    })
}

pub(super) fn read(dirs: &BoscoDirs) -> Result<Documents, String> {
    let models: ModelsFile = read_json(&dirs.models_path())?.unwrap_or_default();
    let mut assignments: Assignments =
        read_json(&dirs.config_dir.join("config.json"))?.unwrap_or_default();
    assignments.workflow_decision = models.workflow_decision.clone();
    Ok(Documents {
        catalogue: models.catalogue(),
        assignments,
    })
}

/// The decision model chosen for new workflow versions, read for the engine.
pub(crate) fn workflow_decision(config_dir: &Path) -> Option<String> {
    read_json::<ModelsFile>(&config_dir.join("models.json"))
        .ok()??
        .workflow_decision
}

/// The bytes of `models.json`, which the runtime's own parser checks before they are written.
pub(super) fn models_text(documents: &Documents) -> Result<String, String> {
    serde_json::to_string_pretty(&ModelsFile::of(documents))
        .map_err(|error| format!("the catalogue cannot be serialised: {error}"))
}

/// `config.json` with the Bosco-owned keys replaced by `assignments` and every other key kept.
fn settings_text(path: &Path, assignments: &Assignments) -> Result<String, String> {
    let mut document: Map<String, Value> = read_json(path)?.unwrap_or_default();
    let owned = serde_json::to_value(assignments)
        .map_err(|error| format!("the assignments cannot be serialised: {error}"))?;
    for key in OWNED_KEYS {
        match owned.get(key) {
            Some(value) => document.insert(key.to_owned(), value.clone()),
            None => document.remove(key),
        };
    }
    serde_json::to_string_pretty(&document)
        .map_err(|error| format!("the assignments cannot be serialised: {error}"))
}

/// Writes both files, each atomically and privately, when they would change. Both are prepared
/// before either is written: a `config.json` that cannot be edited leaves `models.json` as it is.
/// The caller holds the settings lock of `config.json`.
pub(super) fn write(dirs: &BoscoDirs, documents: &Documents) -> Result<(), String> {
    let settings_path = dirs.config_dir.join("config.json");
    let models = models_text(documents)?;
    let settings = settings_text(&settings_path, &documents.assignments)?;
    write_if_changed(&dirs.models_path(), models.as_bytes())?;
    write_if_changed(&settings_path, settings.as_bytes())
}

fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if std::fs::read(path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    crate::private_file::write_atomically(path, bytes)
        .map_err(|error| format!("{} cannot be written: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Given a catalogue with a switched-off connection and a switched-off model
    // When the files are written and read back
    // Then the runtime's sections hold only what is on, and nothing is lost
    #[test]
    fn what_is_switched_off_is_kept_out_of_the_runtimes_sight() {
        let root = tempfile::tempdir().unwrap();
        let dirs = BoscoDirs::under(root.path()).unwrap();
        dirs.create().unwrap();
        let documents = Documents {
            catalogue: serde_json::from_value(json!({
                "providers": {
                    "on": {"base_url": "http://on/v1", "label": "L"},
                    "off": {"base_url": "http://off/v1", "enabled": false}
                },
                "models": [
                    {"provider": "off", "model": "a"},
                    {"provider": "on", "model": "b"},
                    {"provider": "on", "model": "c", "enabled": false}
                ]
            }))
            .unwrap(),
            assignments: serde_json::from_value(json!({"workflow_decision": "on/b"})).unwrap(),
        };
        write(&dirs, &documents).unwrap();
        let file: Value = read_json(&dirs.models_path()).unwrap().unwrap();
        let names = |section: &Value| {
            let names = section.as_object().unwrap().keys();
            names.cloned().collect::<Vec<_>>()
        };
        assert_eq!(names(&file["providers"]), ["on"]);
        assert_eq!(names(&file["models"]), ["on/b"]);
        assert_eq!(names(&file["off"]["models"]), ["off/a", "on/c"]);
        assert_eq!(read(&dirs).unwrap(), documents);
        assert_eq!(workflow_decision(&dirs.config_dir).as_deref(), Some("on/b"));
    }
}
