//! The host's side of administration: the two files the session runtime reads, the credential
//! store, and the persona conversations a model change touches.
//!
//! Nothing here decides anything: the engine validated the document before calling in, and this
//! module only puts it where the runtime looks. Two rules still belong to the host, because they
//! are about the machine rather than the document:
//!
//! - a catalogue is parsed by the provider crate's own parser before it is written, so a document
//!   the runtime would refuse is never installed, and the error text is a diagnostic the operator
//!   can act on;
//! - `config.json` is shared with other clients, so only the keys the assistant owns are replaced.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use assistant_api::admin::{AdminConnectionTest, CredentialState};
use assistant_core::admin::{Assignments, CatalogFormat, Catalogue, Provider};
use assistant_engine::ports::admin::{
    AdminEnvironment, AnnouncedModel, Materialised, PersonaModel, StoredDocuments,
};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use withnav_harness::provider::auth;
use withnav_harness::provider::client::ModelClient;
use withnav_harness::provider::config::{ModelsConfig, ResolvedModel};
use withnav_harness::provider::openai::ClientCache;

use crate::personas::{Persona, Roster};

/// The keys of `config.json` this assistant owns: everything else in the file belongs to another
/// client and is written back untouched.
const OWNED_KEYS: [&str; 3] = ["default_agent", "agents", "layers"];

pub struct HostAdmin {
    config_dir: PathBuf,
    models_path: PathBuf,
    settings_path: PathBuf,
    personas_dir: PathBuf,
    /// The personas the home runs, for the model each one names.
    roster: Roster,
    conversations: BTreeMap<String, PathBuf>,
    clients: ClientCache,
}

impl HostAdmin {
    pub fn new(
        config_dir: PathBuf,
        models_path: PathBuf,
        personas_dir: PathBuf,
        roster: Roster,
        conversations: BTreeMap<String, PathBuf>,
    ) -> Self {
        Self {
            settings_path: config_dir.join("config.json"),
            config_dir,
            models_path,
            personas_dir,
            roster,
            conversations,
            clients: ClientCache::new(),
        }
    }

    /// The provider crate's view of a catalogue document: the exact bytes the runtime parses.
    fn resolved(&self, catalogue: &Value) -> Result<ModelsConfig, String> {
        let text = serde_json::to_string_pretty(catalogue)
            .map_err(|error| format!("the catalogue cannot be serialised: {error}"))?;
        ModelsConfig::parse(&text)
            .map_err(|error| format!("the runtime would refuse this catalogue: {error}"))
    }

    /// A client for `provider`, with the key the runtime would use, ready to read its catalogue.
    fn client(&self, provider: &str, entry: &Provider) -> Result<(ModelClient, Duration), String> {
        let catalogue = self.resolved(&probe_catalogue(provider, entry))?;
        let alias = format!("{provider}/probe");
        let resolved: ResolvedModel = catalogue
            .resolve(&alias)
            .map_err(|error| format!("this connection cannot be used: {error}"))?;
        let key = auth::resolve_key(
            &self.config_dir,
            provider,
            resolved.provider.api_key_env.as_deref(),
        )
        .map_err(|_| {
            format!(
                "no key is available for {provider}: store one, or set the environment variable it names"
            )
        })?;
        let client = ModelClient::for_catalog(provider, &resolved.provider, key, &self.clients)
            .map_err(|error| format!("this connection cannot be used: {error}"))?;
        Ok((
            client,
            Duration::from_millis(resolved.provider.connect_timeout_ms.max(1)),
        ))
    }

    async fn discover_now(
        &self,
        provider: &str,
        entry: &Provider,
    ) -> Result<Vec<AnnouncedModel>, String> {
        let (client, budget) = self.client(provider, entry)?;
        let announced = client
            .get_json("models", budget, &CancellationToken::new())
            .await
            .map_err(|error| format!("the model list could not be read: {error}"))?;
        let announced: Value = serde_json::from_slice(&announced)
            .map_err(|_| "the model list is not JSON".to_owned())?;
        Ok(announced_models(&announced))
    }

    async fn test_connection_now(&self, provider: &str, entry: &Provider) -> AdminConnectionTest {
        let started = std::time::Instant::now();
        let outcome = self
            .discover_now(provider, entry)
            .await
            .map(|models| models.len());
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match outcome {
            Ok(count) => AdminConnectionTest {
                provider: provider.to_owned(),
                ok: true,
                status: Some(200),
                models: Some(count),
                error: None,
                elapsed_ms,
            },
            Err(error) => AdminConnectionTest {
                provider: provider.to_owned(),
                ok: false,
                status: None,
                models: None,
                error: Some(error),
                elapsed_ms,
            },
        }
    }
}

impl AdminEnvironment for HostAdmin {
    fn read_documents(&self) -> Result<StoredDocuments, String> {
        let read = |path: &Path| -> Result<Option<Vec<u8>>, String> {
            match std::fs::read(path) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(format!("{} cannot be read: {error}", path.display())),
            }
        };
        Ok(StoredDocuments {
            catalogue: read(&self.models_path)?,
            assignments: read(&self.settings_path)?,
        })
    }

    fn write_documents(
        &self,
        catalogue: &Value,
        assignments: &Value,
    ) -> Result<(Materialised, Materialised), String> {
        // Parsed exactly as the runtime parses it, before anything is written.
        self.resolved(catalogue)?;
        let catalogue_bytes = serde_json::to_vec_pretty(catalogue)
            .map_err(|error| format!("the catalogue cannot be serialised: {error}"))?;
        let catalogue_outcome = write_if_changed(&self.models_path, &catalogue_bytes)?;

        // `config.json` keeps every key another client wrote; only the assistant's own are replaced.
        let mut document: Map<String, Value> = match std::fs::read(&self.settings_path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                format!(
                    "{} is not a JSON object, so it cannot be edited from here: {error}",
                    self.settings_path.display()
                )
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Map::new(),
            Err(error) => {
                return Err(format!(
                    "{} cannot be read: {error}",
                    self.settings_path.display()
                ));
            }
        };
        let owned = assignments
            .as_object()
            .ok_or_else(|| "the assignments document is not an object".to_owned())?;
        for key in OWNED_KEYS {
            match owned.get(key) {
                Some(value) => {
                    document.insert(key.to_owned(), value.clone());
                }
                None => {
                    document.remove(key);
                }
            }
        }
        let settings_bytes = serde_json::to_vec_pretty(&Value::Object(document))
            .map_err(|error| format!("the assignments cannot be serialised: {error}"))?;
        let settings_outcome = write_if_changed(&self.settings_path, &settings_bytes)?;
        Ok((catalogue_outcome, settings_outcome))
    }

    fn documents_match(&self, catalogue: &Value, assignments: &Value) -> bool {
        // The database is the source of truth. A file that no longer says what the stored document
        // materialises to reads as out of sync, so the screen says so instead of pretending, and the
        // next accepted write overwrites that hand edit.
        //
        // Compared through the same conversion the import uses, so the same content spelled another
        // way (compact, another key order, a default left implicit) is not a divergence, and the
        // files are not rewritten for it.
        let same_catalogue = read_runtime(&self.models_path)
            .and_then(|held| Catalogue::from_runtime_file(held).accepted())
            .zip(Catalogue::from_runtime_file(catalogue.clone()).accepted())
            .is_some_and(|(held, wanted)| comparable(&held) == comparable(&wanted));
        let same_settings = read_runtime(&self.settings_path)
            .and_then(|held| Assignments::from_runtime_file(held).accepted())
            .zip(
                Assignments::from_runtime_file(with_owned_keys(&self.settings_path, assignments))
                    .accepted(),
            )
            .is_some_and(|(held, wanted)| comparable(&held) == comparable(&wanted));
        same_catalogue && same_settings
    }

    fn credential(&self, provider: &str, api_key_env: Option<&str>) -> CredentialState {
        match auth::key_source(&self.config_dir, provider, api_key_env) {
            Ok("auth_store") => CredentialState::Stored,
            Ok("environment") => CredentialState::Environment,
            _ => CredentialState::Missing,
        }
    }

    fn store_key(&self, provider: &str, key: &str) -> Result<bool, String> {
        let replaced = auth::load_store(&self.config_dir)
            .map(|store| store.providers.contains_key(provider))
            .unwrap_or(false);
        auth::set_key(&self.config_dir, provider, key)
            .map_err(|error| format!("the key could not be stored: {error}"))?;
        Ok(replaced)
    }

    fn clear_key(&self, provider: &str) -> Result<bool, String> {
        match auth::remove_key(&self.config_dir, provider) {
            Ok(()) => Ok(true),
            Err(withnav_harness::provider::error::ProviderError::MissingApiKey) => Ok(false),
            Err(error) => Err(format!("the key could not be cleared: {error}")),
        }
    }

    fn discover<'a>(
        &'a self,
        provider: &'a str,
        entry: &'a Provider,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<AnnouncedModel>, String>> + Send + 'a>> {
        Box::pin(self.discover_now(provider, entry))
    }

    fn test_connection<'a>(
        &'a self,
        provider: &'a str,
        entry: &'a Provider,
    ) -> Pin<Box<dyn Future<Output = AdminConnectionTest> + Send + 'a>> {
        Box::pin(self.test_connection_now(provider, entry))
    }

    fn persona_models(&self) -> Vec<PersonaModel> {
        self.roster
            .personas()
            .filter_map(|persona: &Persona| {
                let file = crate::personas::definition_file(&self.personas_dir, persona);
                let text = std::fs::read_to_string(file).ok()?;
                let model = crate::personas::model_of(&text)?;
                Some(PersonaModel {
                    persona: persona.id().to_owned(),
                    model,
                })
            })
            .collect()
    }

    fn conversations_on(&self, alias: &str) -> u64 {
        // Each persona's conversation database records the model a conversation is pinned to, so
        // counting is one read per persona, and a database that cannot be read counts as none
        // rather than blocking an administrative edit.
        self.conversations
            .values()
            .map(|path| count_pinned(path, alias))
            .sum()
    }
}

/// What one connection announced, as the discovery body shows it.
fn announced_models(announced: &Value) -> Vec<AnnouncedModel> {
    announced
        .get("data")
        .and_then(Value::as_array)
        .map(|models| {
            models
                .iter()
                .filter_map(|model| {
                    let id = model.get("id")?.as_str()?.to_owned();
                    Some(AnnouncedModel {
                        id,
                        context_window: model
                            .get("context_length")
                            .or_else(|| model.get("context_window"))
                            .and_then(Value::as_u64),
                        max_output_tokens: model
                            .pointer("/top_provider/max_completion_tokens")
                            .or_else(|| model.get("max_output_tokens"))
                            .and_then(Value::as_u64),
                        supports_tools: model
                            .get("supported_parameters")
                            .and_then(Value::as_array)
                            .is_some_and(|parameters| {
                                parameters.iter().any(|value| value == "tools")
                            }),
                        effort_tiers: model
                            .pointer("/capabilities/effort_tiers")
                            .and_then(Value::as_array)
                            .map(|tiers| {
                                tiers
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .map(str::to_owned)
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A one-connection catalogue holding one synthetic alias, so a probe has an identity to resolve
/// through the runtime's own parser; nothing of it is ever stored.
fn probe_catalogue(provider: &str, entry: &Provider) -> Value {
    let mut provider_entry = Map::new();
    provider_entry.insert("base_url".into(), Value::String(entry.base_url.clone()));
    if let Some(env) = &entry.api_key_env {
        provider_entry.insert("api_key_env".into(), Value::String(env.clone()));
    }
    if let Some(headers) = &entry.headers
        && !headers.is_empty()
    {
        provider_entry.insert(
            "headers".into(),
            serde_json::to_value(headers).unwrap_or(Value::Null),
        );
    }
    provider_entry.insert(
        "connect_timeout_ms".into(),
        Value::from(entry.connect_timeout_ms),
    );
    provider_entry.insert(
        "request_timeout_ms".into(),
        Value::from(entry.request_timeout_ms),
    );
    if let Some(format) = entry.catalog_format {
        provider_entry.insert(
            "catalog_format".into(),
            Value::String(
                match format {
                    CatalogFormat::Omniroute => "omniroute",
                }
                .to_owned(),
            ),
        );
    }
    let alias = format!("{provider}/probe");
    let model = serde_json::json!({
        "provider": provider,
        "model": "probe",
        "api": "chat",
        "supports_tools": false
    });
    let mut providers = Map::new();
    providers.insert(provider.to_owned(), Value::Object(provider_entry));
    let mut models = Map::new();
    models.insert(alias, model);
    serde_json::json!({ "providers": providers, "models": models })
}

/// A file as a JSON document, when it exists and parses.
fn read_runtime(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A document as comparable JSON: `None` when it cannot be serialised, which reads as "differs".
fn comparable<T: serde::Serialize>(document: &T) -> Option<Value> {
    serde_json::to_value(document).ok()
}

/// `assignments` merged into the keys of `config.json` this assistant owns, leaving every other
/// key of that shared file where it is: the bytes a materialisation would produce.
fn with_owned_keys(path: &Path, assignments: &Value) -> Value {
    let mut document: Map<String, Value> = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    if let Some(owned) = assignments.as_object() {
        for key in OWNED_KEYS {
            match owned.get(key) {
                Some(value) => {
                    document.insert(key.to_owned(), value.clone());
                }
                None => {
                    document.remove(key);
                }
            }
        }
    }
    Value::Object(document)
}

/// Write `bytes` to `path` when they differ, atomically and privately; `Unchanged` otherwise.
fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<Materialised, String> {
    if let Ok(existing) = std::fs::read(path)
        && existing == bytes
    {
        return Ok(Materialised::Unchanged);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{} cannot be created: {error}", parent.display()))?;
    }
    crate::persona_editor::write_atomically(path, bytes)
        .map_err(|error| format!("{} cannot be written: {error}", path.display()))?;
    Ok(Materialised::Written)
}

/// How many conversations of `path` are pinned to `alias`. The column exists in every persona
/// database the harness writes; a database without it, or unreadable, yields none.
fn count_pinned(path: &Path, alias: &str) -> u64 {
    let Ok(connection) =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return 0;
    };
    connection
        .query_row(
            "SELECT count(*) FROM sessions WHERE model=?1",
            [alias],
            |row| row.get::<_, i64>(0),
        )
        .ok()
        .and_then(|count| u64::try_from(count).ok())
        .unwrap_or(0)
}

/// Whether the stored assignments name a model the catalogue no longer holds, for the screen to
/// warn about before a removal.
pub fn unassigned_models(assignments: &Assignments, catalogue: &Catalogue) -> Vec<String> {
    let aliases = catalogue.enabled_aliases();
    assignments
        .used_aliases()
        .into_iter()
        .filter(|alias| !aliases.contains(alias))
        .collect()
}

impl crate::persona_host::PersonaHost {
    /// The administration environment over this host: the files the personas already read, the
    /// home's credential store, and each persona's conversation database.
    pub fn admin_environment(&self) -> std::sync::Arc<HostAdmin> {
        let core = self.core();
        let conversations = core
            .services
            .keys()
            .map(|persona| {
                (
                    persona.id().to_owned(),
                    core.dirs
                        .data_dir
                        .join("personas")
                        .join(format!("{}.db", persona.id())),
                )
            })
            .collect();
        std::sync::Arc::new(HostAdmin::new(
            core.dirs.config_dir.clone(),
            core.dirs.models_path(),
            core.dirs.personas_dir.clone(),
            (*core.started).clone(),
            conversations,
        ))
    }
}
