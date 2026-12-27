//! A change of one settings document, as `settings_propose` prepares it: saved as the
//! Administration page saves it, on the revision it was prepared on.

use std::sync::Arc;

use assistant_api::web::Diagnostic;
use assistant_engine::RetentionSaved;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{Change as Accepted, Content, Line, Prepared, Refused, Sheet};
use crate::administration::Administration;
use crate::persona_host::HostCore;
use crate::settings::{
    BackupsWriteOutcome, ConversationWriteOutcome, SettingsWriteOutcome, TimeZoneWriteOutcome,
};
use crate::settings_tools::{
    DOCUMENTS, Document, broken, check, fits, left_out, shown, sound, warnings,
};

const STALE: &str = "Ces réglages ont changé depuis cette proposition : demandez-en une nouvelle.";

#[derive(Serialize, Deserialize)]
pub(crate) struct Change {
    document: String,
    revision: Value,
    changes: Map<String, Value>,
    /// The runs whose erasure the warning announced: what accepting agrees to.
    runs: Option<u64>,
}

fn document(id: &str) -> Option<&'static Document> {
    DOCUMENTS.iter().find(|document| document.id == id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    document: String,
    changes: Map<String, Value>,
}

pub(crate) fn prepare(host: &Arc<HostCore>, args: Value) -> Result<Prepared, Refused> {
    let invalid = |message: String| ("invalid_arguments", message);
    let args: Args =
        serde_json::from_value(args).map_err(|e| invalid(format!("settings_propose: {e}")))?;
    let Some(document) = document(&args.document) else {
        return Err(invalid(format!(
            "no document {:?} here; the owner finds it in {}",
            args.document,
            left_out(&args.document)
        )));
    };
    let now = sound(host, document).map_err(|problem| ("unavailable", problem))?;
    let mut after = now.values.clone();
    let mut changes = Map::new();
    let mut lines = Vec::new();
    let mut problems = Vec::new();
    for (key, value) in args.changes {
        match document.fields.iter().find(|f| f.key == key) {
            None => problems.push(format!(
                "{key} cannot be changed here; the owner finds it in {}",
                left_out(&key)
            )),
            Some(_) if key == "review" => problems.push(format!(
                "review decides what needs the owner's agreement: only he changes it, in {}",
                document.page
            )),
            Some(field) if !fits(field.kind, &value) => {
                problems.push(format!("{key}: must be {}", field.bounds));
            }
            Some(field) => {
                if now.values[&key] != value {
                    let name = match field.key {
                        "per_persona" | "total" | "per_hour" => {
                            format!("Tâches automatiques : {}", field.name)
                        }
                        _ if document.id == "backups" => format!("Sauvegardes : {}", field.name),
                        _ => field.name.to_owned(),
                    };
                    let said = |value| shown(field.key, value, &now.defaults);
                    lines.push(Line::new(
                        &name,
                        format!("{} → {}", said(&now.values[&key]), said(&value)),
                    ));
                    changes.insert(key.clone(), value.clone());
                }
                after.insert(key, value);
            }
        }
    }
    let failed = |error: String| {
        tracing::warn!(document = document.id, %error, "preparing settings failed");
        ("unavailable", broken(document))
    };
    problems.extend(
        check(host, document.id, &after)
            .map_err(failed)?
            .into_iter()
            .map(|d| format!("{}: {}", d.path.trim_start_matches('/'), d.message)),
    );
    if !problems.is_empty() {
        return Err((
            "invalid_settings",
            json!({"saved": false, "problems": problems}).to_string(),
        ));
    }
    if changes.is_empty() {
        return Err(invalid(
            "nothing to change: these are the present values".into(),
        ));
    }
    let (warnings, runs) = warnings(host, document.id, &now.values, &after).map_err(failed)?;
    lines.push(Line::new("S’applique", document.applies.to_owned()));
    let sheet = Sheet {
        lines,
        warnings,
        link: Some(format!("#administration/reglages/{}", document.part)),
        ..Sheet::accepted_by("Enregistrer")
    };
    Ok(Prepared {
        kind: "setting",
        target: Some(document.id.to_owned()),
        summary: format!("Réglages : {}", document.title),
        replaces: None,
        content: Content {
            sheet,
            change: Accepted::Setting(Change {
                document: document.id.to_owned(),
                revision: now.revision,
                changes,
                runs,
            }),
        },
    })
}

impl Change {
    pub(super) fn blocked(&self, host: &HostCore) -> Option<String> {
        match sound(host, document(&self.document)?) {
            Err(problem) => Some(problem),
            Ok(now) => (now.revision != self.revision).then(|| STALE.to_owned()),
        }
    }

    pub(super) async fn apply(self, host: &HostCore, admin: &Administration) -> Result<(), String> {
        let document = document(&self.document).ok_or_else(|| STALE.to_owned())?;
        let mut values = sound(host, document)?.values;
        values.extend(self.changes);
        let mut request = Value::Object(values);
        request["revision"] = self.revision;
        match document.id {
            "settings" => {
                let telegram = crate::settings::read(&admin.config_dir)?.telegram;
                let revision = request["revision"].take();
                if let Some(values) = request.as_object_mut() {
                    values.remove("revision");
                }
                let request =
                    json!({"revision": revision, "telegram": telegram, "auto_tasks": request});
                match admin.settings(&of(request)?).await? {
                    SettingsWriteOutcome::Applied(_) => Ok(()),
                    SettingsWriteOutcome::Stale { .. } => Err(STALE.to_owned()),
                    SettingsWriteOutcome::Refused(errors) => Err(said(errors)),
                }
            }
            "timezone" => match admin.time_zone(&of(request)?).await? {
                TimeZoneWriteOutcome::Applied(_) => Ok(()),
                TimeZoneWriteOutcome::Stale { .. } => Err(STALE.to_owned()),
                TimeZoneWriteOutcome::Refused(errors) => Err(said(errors)),
            },
            "conversations" => match admin.conversations(of(request)?).await? {
                ConversationWriteOutcome::Applied(_) => Ok(()),
                ConversationWriteOutcome::Stale { .. } => Err(STALE.to_owned()),
                ConversationWriteOutcome::Refused(errors) => Err(said(errors)),
                ConversationWriteOutcome::Unconfirmed => {
                    Err("La relecture se change dans Administration.".to_owned())
                }
            },
            "retention" => {
                request["confirmed_runs"] = json!(self.runs.unwrap_or_default());
                match admin.engine.save_retention(&of(request)?).await {
                    Ok(RetentionSaved::Applied(_)) => Ok(()),
                    Ok(RetentionSaved::Stale(_)) => Err(STALE.to_owned()),
                    Ok(RetentionSaved::Unconfirmed(runs)) => Err(format!(
                        "Ce sont maintenant {runs} exécutions qui seraient effacées : demandez une nouvelle proposition."
                    )),
                    Ok(RetentionSaved::Refused(errors)) => Err(said(errors)),
                    Err(error) => Err(error.to_string()),
                }
            }
            _ => match admin.backups(&of(request)?).await? {
                BackupsWriteOutcome::Applied => Ok(()),
                BackupsWriteOutcome::Stale { .. } => Err(STALE.to_owned()),
                BackupsWriteOutcome::Refused(errors) => Err(said(errors)),
            },
        }
    }
}

fn of<T: DeserializeOwned>(request: Value) -> Result<T, String> {
    serde_json::from_value(request).map_err(|error| error.to_string())
}

fn said(errors: Vec<Diagnostic>) -> String {
    let said: Vec<String> = errors.into_iter().map(|d| d.message).collect();
    said.join(" ; ")
}
