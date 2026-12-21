//! Reading the runtime's own files back into the document.
//!
//! `config/models.json` and `config/config.json` are not shaped like the administration document:
//! the catalogue keys its models by alias, and neither file carries a display label or an enable
//! flag. A home that has only ever been configured by hand therefore needs this conversion before
//! its files can become the first revision, which is what makes the first import lossless instead
//! of all-or-nothing.
//!
//! The conversion is deliberately permissive about what it *does not* know (a label, a disabled
//! entry: those cannot appear in a file) and strict about what it does: an alias whose key does not
//! match its own gateway and id, a provider that is not declared, or an unknown field is reported
//! at its pointer, exactly as the document validator would.

use assistant_api::web::Diagnostic;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

use super::catalogue::{Catalogue, Model, Provider};
use super::{Checked, VERSION};

fn diag(code: &'static str, path: String, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        path,
        step_id: None,
        message: message.into(),
    }
}

fn has_unknown(object: &Map<String, Value>, allowed: &[&str]) -> Option<String> {
    object
        .keys()
        .find(|key| !allowed.contains(&key.as_str()))
        .cloned()
}

impl Catalogue {
    /// `config/models.json` as a document, or one diagnostic per problem at its pointer.
    pub fn from_runtime_file(document: Value) -> Checked<Self> {
        let Some(root) = document.as_object() else {
            return Checked::Invalid(vec![diag(
                "admin_shape",
                String::new(),
                "the file is a JSON object with `providers` and `models`",
            )]);
        };
        if let Some(unknown) = has_unknown(root, &["providers", "models"]) {
            return Checked::Invalid(vec![diag(
                "admin_shape",
                format!("/{unknown}"),
                "the runtime's catalogue holds `providers` and `models` only",
            )]);
        }
        let mut errors = Vec::new();
        let mut providers = BTreeMap::new();
        let Some(raw_providers) = root.get("providers").and_then(Value::as_object) else {
            return Checked::Invalid(vec![diag(
                "admin_shape",
                "/providers".into(),
                "`providers` is an object keyed by connection name",
            )]);
        };
        for (name, raw) in raw_providers {
            let base = format!("/providers/{name}");
            let Some(object) = raw.as_object() else {
                errors.push(diag("admin_shape", base, "a connection is an object"));
                continue;
            };
            if let Some(unknown) = has_unknown(
                object,
                &[
                    "base_url",
                    "api_key_env",
                    "headers",
                    "connect_timeout_ms",
                    "request_timeout_ms",
                    "catalog_format",
                ],
            ) {
                errors.push(diag(
                    "admin_shape",
                    format!("{base}/{unknown}"),
                    "not a connection field the runtime reads",
                ));
                continue;
            }
            let provider: Provider = match serde_json::from_value(raw.clone()) {
                Ok(provider) => provider,
                Err(error) => {
                    errors.push(diag("admin_shape", base, error.to_string()));
                    continue;
                }
            };
            providers.insert(name.clone(), provider);
        }
        let mut models = Vec::new();
        let Some(raw_models) = root.get("models").and_then(Value::as_object) else {
            return Checked::Invalid(vec![diag(
                "admin_shape",
                "/models".into(),
                "`models` is an object keyed by `gateway/upstream-id`",
            )]);
        };
        for (alias, raw) in raw_models {
            let base = format!("/models/{alias}");
            let Some(object) = raw.as_object() else {
                errors.push(diag("admin_shape", base, "a model is an object"));
                continue;
            };
            if let Some(unknown) = has_unknown(
                object,
                &[
                    "provider",
                    "model",
                    "api",
                    "context_window",
                    "max_input_tokens",
                    "max_message_tokens",
                    "max_output_tokens",
                    "supports_tools",
                    "supports_parallel_tool_calls",
                    "images",
                    "thinking",
                    "default_variant",
                    "variants",
                    "reasoning_history",
                ],
            ) {
                errors.push(diag(
                    "admin_shape",
                    format!("{base}/{unknown}"),
                    "not a model field the runtime reads",
                ));
                continue;
            }
            let model: Model = match serde_json::from_value(raw.clone()) {
                Ok(model) => model,
                Err(error) => {
                    errors.push(diag("admin_shape", base, error.to_string()));
                    continue;
                }
            };
            // The runtime's key is the alias the owner later names; a key that disagrees with its
            // own identity would silently resolve to another model.
            if model.alias() != *alias {
                errors.push(diag(
                    "alias_mismatch",
                    base,
                    format!(
                        "the key names {alias} but the model declares {}",
                        model.alias()
                    ),
                ));
                continue;
            }
            models.push(model);
        }
        if !errors.is_empty() {
            return Checked::Invalid(errors);
        }
        let catalogue = Self {
            version: VERSION,
            providers,
            models,
        };
        match catalogue.validate() {
            errors if errors.is_empty() => Checked::Ok(catalogue),
            errors => Checked::Invalid(errors),
        }
    }
}

/// What one connection entry of the runtime's file looks like, for the tests of this module.
#[cfg(test)]
fn sample_runtime_file() -> Value {
    serde_json::json!({
        "providers": {
            "omniroute": {
                "base_url": "https://omniroute.example/v1",
                "api_key_env": "ASSISTANT_OMNIROUTE_KEY",
                "catalog_format": "omniroute"
            }
        },
        "models": {
            "omniroute/combo/deepseek-v4-flash": {
                "provider": "omniroute",
                "model": "combo/deepseek-v4-flash",
                "api": "chat",
                "context_window": 1000000,
                "supports_tools": true,
                "variants": {"high": {"reasoning_effort": "high"}}
            },
            "omniroute/openrouter/typesafe/jev-1.14": {
                "provider": "omniroute",
                "model": "openrouter/typesafe/jev-1.14",
                "api": "systemone"
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::catalogue::{Api, CatalogFormat, ReasoningHistory};

    #[test]
    fn the_runtimes_file_becomes_the_document() {
        let Checked::Ok(catalogue) = Catalogue::from_runtime_file(sample_runtime_file()) else {
            panic!("refused");
        };
        assert_eq!(catalogue.version, VERSION);
        assert_eq!(catalogue.models.len(), 2);
        assert_eq!(
            catalogue.providers["omniroute"].catalog_format,
            Some(CatalogFormat::Omniroute)
        );
        // A hand-written file has no labels and no disabled entries: those are the screen's own.
        assert!(catalogue.models.iter().all(|model| model.enabled));
        assert!(catalogue.models.iter().all(|model| model.label.is_none()));
        assert_eq!(
            catalogue
                .models
                .iter()
                .find(|model| model.alias() == "omniroute/openrouter/typesafe/jev-1.14")
                .unwrap()
                .api,
            Api::SystemOne
        );
        assert_eq!(
            catalogue.materialised()["models"]["omniroute/combo/deepseek-v4-flash"]["variants"]["high"]
                ["reasoning_effort"],
            serde_json::json!("high")
        );
        assert_eq!(
            catalogue.models[0].reasoning_history,
            ReasoningHistory::Preserve
        );
    }

    #[test]
    fn a_key_that_disagrees_with_its_identity_is_refused() {
        let mut file = sample_runtime_file();
        file["models"]["omniroute/other"] =
            file["models"]["omniroute/combo/deepseek-v4-flash"].clone();
        let Checked::Invalid(errors) = Catalogue::from_runtime_file(file) else {
            panic!("accepted a key that names another model");
        };
        assert!(
            errors
                .iter()
                .any(|error| error.code == "alias_mismatch"
                    && error.path == "/models/omniroute/other"),
            "{errors:?}"
        );
    }

    #[test]
    fn an_unknown_field_and_a_bad_url_are_refused_at_their_pointer() {
        let mut file = sample_runtime_file();
        file["models"]["omniroute/combo/deepseek-v4-flash"]["tools"] = serde_json::json!([]);
        let Checked::Invalid(errors) = Catalogue::from_runtime_file(file) else {
            panic!("accepted an unknown field");
        };
        assert_eq!(
            errors[0].path,
            "/models/omniroute/combo/deepseek-v4-flash/tools"
        );

        let mut file = sample_runtime_file();
        file["providers"]["omniroute"]["base_url"] = serde_json::json!("omniroute.example/v1");
        let Checked::Invalid(errors) = Catalogue::from_runtime_file(file) else {
            panic!("accepted a relative URL");
        };
        assert_eq!(errors[0].path, "/providers/omniroute/base_url");
    }
}
