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
    AdminEnvironment, AnnouncedModel, PersonaModel, StoredDocuments,
};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use withnav_harness::provider::auth;
use withnav_harness::provider::client::ModelClient;
use withnav_harness::provider::config::{ModelsConfig, ResolvedModel};
use withnav_harness::provider::error::ProviderError;
use withnav_harness::provider::openai::ClientCache;

use crate::personas::{Persona, Roster};

/// The keys of `config.json` this assistant owns: everything else in the file belongs to another
/// client and is written back untouched.
const OWNED_KEYS: [&str; 3] = ["default_agent", "agents", "layers"];

#[cfg(test)]
mod suggestion_tests {
    use super::*;

    #[tokio::test]
    async fn a_public_catalogue_fixture_suggests_capabilities_for_a_prefixed_id() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/api.json", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 1024];
            let n = socket.read(&mut request).await.unwrap();
            assert!(request[..n].starts_with(b"GET /api.json HTTP/1.1"));
            let body =
                r#"{"test":{"models":{"model-1":{"limit":{"context":32000},"tool_call":false}}}}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let catalogue = fetch_models_dev(&endpoint).await.unwrap();
        server.await.unwrap();
        assert_eq!(
            find_suggestion(&catalogue, "proxy/model-1"),
            Some(serde_json::json!({
                "context_window": 32000, "supports_tools": false,
                "capability_sources": {"context_window": "models_dev", "supports_tools": "models_dev"}
            }))
        );
    }

    fn catalogue_of(entries: &[(&str, &str, u64)]) -> Value {
        let mut providers = serde_json::Map::new();
        for (vendor, model, context) in entries {
            providers
                .entry((*vendor).to_owned())
                .or_insert_with(|| serde_json::json!({"models": {}}))["models"][*model] =
                serde_json::json!({"limit": {"context": context}});
        }
        Value::Object(providers)
    }

    // Given a bare id that two vendors list with different limits
    // When a suggestion is looked up
    // Then nothing is suggested: picking the first vendor in map order would be a guess
    #[test]
    fn a_bare_id_listed_by_vendors_that_disagree_suggests_nothing() {
        let catalogue = catalogue_of(&[("alpha", "shared", 8_000), ("beta", "shared", 32_000)]);
        assert_eq!(find_suggestion(&catalogue, "shared"), None);
        assert_eq!(find_suggestion(&catalogue, "gateway/shared"), None);
    }

    // Given a bare id that two vendors list with the same limits, and one only a vendor lists
    // When a suggestion is looked up
    // Then the agreeing vendors and the sole vendor each give their one answer
    #[test]
    fn an_unambiguous_bare_id_is_suggested() {
        let catalogue = catalogue_of(&[
            ("alpha", "same", 8_000),
            ("beta", "same", 8_000),
            ("beta", "sole", 4_000),
        ]);
        assert_eq!(
            find_suggestion(&catalogue, "same").unwrap()["context_window"],
            8_000
        );
        assert_eq!(
            find_suggestion(&catalogue, "gateway/sole").unwrap()["context_window"],
            4_000
        );
        assert_eq!(find_suggestion(&catalogue, "absent"), None);
    }

    // Given a vendor-qualified id whose vendor lists the model, and another vendor listing the
    //   same bare id differently
    // When a suggestion is looked up
    // Then the named vendor's entry wins: the qualification is not ambiguous
    #[test]
    fn a_vendor_qualified_id_names_its_vendor() {
        let catalogue = catalogue_of(&[("alpha", "m", 8_000), ("beta", "m", 32_000)]);
        assert_eq!(
            find_suggestion(&catalogue, "beta/m").unwrap()["context_window"],
            32_000
        );
    }

    #[tokio::test]
    async fn the_models_dev_cache_keeps_a_fetch_until_its_ttl_and_never_keeps_a_failure() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = AtomicUsize::new(0);
        let fetch = |fail: bool| {
            let calls = &calls;
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                if fail {
                    Err("down")
                } else {
                    Ok(serde_json::json!({}))
                }
            }
        };
        let cache = ModelsDevCache::new(Duration::from_secs(3_600));
        assert!(cache.get(|| fetch(true)).await.is_err());
        assert!(cache.get(|| fetch(false)).await.is_ok());
        assert!(cache.get(|| fetch(true)).await.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2, "a failure is not cached");
        let expired = ModelsDevCache::new(Duration::ZERO);
        assert!(expired.get(|| fetch(false)).await.is_ok());
        assert!(expired.get(|| fetch(false)).await.is_ok());
        assert_eq!(
            calls.load(Ordering::SeqCst),
            4,
            "an expired entry is fetched again"
        );
    }
}

/// How long a fetched models.dev catalogue is served before it is fetched again: the catalogue
/// changes when vendors ship models (days apart), and a process that runs for weeks must not keep
/// suggesting from the day it first asked.
const MODELS_DEV_TTL: Duration = Duration::from_secs(6 * 60 * 60);

/// One fetched document served until it is older than `ttl`. A failed fetch is never stored, and
/// the lock is held across the fetch so concurrent callers share one request.
struct ModelsDevCache {
    ttl: Duration,
    entry: tokio::sync::Mutex<Option<(std::time::Instant, std::sync::Arc<Value>)>>,
}

impl ModelsDevCache {
    const fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            entry: tokio::sync::Mutex::const_new(None),
        }
    }

    async fn get<F, Fut>(&self, fetch: F) -> Result<std::sync::Arc<Value>, &'static str>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<Value, &'static str>>,
    {
        let mut entry = self.entry.lock().await;
        if let Some((fetched, catalogue)) = entry.as_ref()
            && fetched.elapsed() < self.ttl
        {
            return Ok(std::sync::Arc::clone(catalogue));
        }
        let catalogue = std::sync::Arc::new(fetch().await?);
        *entry = Some((std::time::Instant::now(), std::sync::Arc::clone(&catalogue)));
        Ok(catalogue)
    }
}

pub(crate) async fn suggest_capabilities(id: &str) -> Result<Option<Value>, &'static str> {
    static CATALOGUE: ModelsDevCache = ModelsDevCache::new(MODELS_DEV_TTL);
    let catalogue = CATALOGUE
        .get(|| fetch_models_dev("https://models.dev/api.json"))
        .await?;
    Ok(find_suggestion(&catalogue, id))
}

async fn fetch_models_dev(url: &str) -> Result<Value, &'static str> {
    const FAILED: &str = "the models.dev catalogue could not be fetched";
    const MAX_BYTES: usize = 16 * 1024 * 1024;
    let mut response = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| FAILED)?
        .get(url)
        .send()
        .await
        .map_err(|_| FAILED)?;
    if !response.status().is_success() {
        return Err(FAILED);
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| FAILED)? {
        if chunk.len() > MAX_BYTES - body.len() {
            return Err("the models.dev catalogue exceeds the size limit");
        }
        body.extend_from_slice(&chunk);
    }
    let catalogue: Value =
        serde_json::from_slice(&body).map_err(|_| "the models.dev catalogue is not valid JSON")?;
    if !catalogue.is_object() {
        return Err("the models.dev catalogue has an invalid shape");
    }
    Ok(catalogue)
}

/// The capabilities models.dev states for `id`, only when it names one model without guessing.
///
/// Tried in order, the first step that finds anything decides: the id as `vendor/model`, the id
/// verbatim, then the id without its first segment (a connection's own prefix). Several vendors
/// listing a bare id is a match only when they state the same capabilities; picking the first in
/// map order would present another model's limits as this one's.
fn find_suggestion(catalogue: &Value, id: &str) -> Option<Value> {
    let providers = catalogue.as_object()?;
    let listed = |key: &str| -> Vec<&Value> {
        providers
            .values()
            .filter_map(|provider| provider["models"].get(key))
            .collect()
    };
    let qualified = id.split_once('/').and_then(|(vendor, model)| {
        providers
            .get(vendor)
            .and_then(|provider| provider["models"].get(model))
    });
    let candidates = match qualified {
        Some(model) => vec![model],
        None => {
            let verbatim = listed(id);
            match (verbatim.is_empty(), id.split_once('/')) {
                (true, Some((_, suffix))) => listed(suffix),
                _ => verbatim,
            }
        }
    };
    let mut suggestions = candidates.into_iter().map(capabilities_of);
    let first = suggestions.next()?;
    suggestions.all(|other| other == first).then_some(first)
}

fn capabilities_of(model: &Value) -> Value {
    let mut fields = Map::new();
    for (name, value) in [
        (
            "context_window",
            model["limit"]["context"]
                .as_u64()
                .filter(|n| *n > 0)
                .map(Value::from),
        ),
        (
            "max_output_tokens",
            model["limit"]["output"]
                .as_u64()
                .filter(|n| *n > 0)
                .map(Value::from),
        ),
        (
            "supports_tools",
            model["tool_call"].as_bool().map(Value::from),
        ),
        (
            "images",
            model["modalities"]["input"].as_array().map(|modalities| {
                Value::Bool(
                    modalities
                        .iter()
                        .any(|entry| entry.as_str() == Some("image")),
                )
            }),
        ),
    ] {
        if let Some(value) = value {
            fields.insert(name.into(), value);
        }
    }
    let sources: Map<String, Value> = fields
        .keys()
        .map(|key| (key.clone(), Value::from("models_dev")))
        .collect();
    fields.insert("capability_sources".into(), Value::Object(sources));
    Value::Object(fields)
}

/// Why a connection did not give its list of models.
struct ProbeFailure {
    /// Stable, for the page to say in its own words ([`AdminConnectionTest::reason`]).
    reason: &'static str,
    /// The status the server answered with, when that is the failure.
    status: Option<u16>,
    message: String,
}

impl ProbeFailure {
    fn new(reason: &'static str, message: String) -> Self {
        Self {
            reason,
            status: None,
            message,
        }
    }

    fn of(error: &ProviderError) -> Self {
        let (reason, status) = match error {
            // The provider client gives its own deadline the status 0.
            ProviderError::Api { status: 0, .. } => ("timeout", None),
            ProviderError::Api { status, .. } => ("status", Some(*status)),
            ProviderError::MalformedResponse(_) => ("not_a_list", None),
            ProviderError::TooLarge(_) => ("too_large", None),
            ProviderError::Http(error) if error.is_timeout() => ("timeout", None),
            _ => ("unreachable", None),
        };
        Self {
            reason,
            status,
            message: format!("the model list could not be read: {error}"),
        }
    }
}

pub struct HostAdmin {
    core: Option<std::sync::Weak<crate::persona_host::HostCore>>,
    config_dir: PathBuf,
    models_path: PathBuf,
    settings_path: PathBuf,
    personas_dir: PathBuf,
    /// The personas the home runs, for the model each one names.
    roster: Roster,
    conversations: BTreeMap<String, PathBuf>,
    clients: ClientCache,
    /// Held around each change of the stored keys: it reads the whole file, then replaces it.
    keys: std::sync::Mutex<()>,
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
            core: None,
            settings_path: config_dir.join("config.json"),
            config_dir,
            models_path,
            personas_dir,
            roster,
            conversations,
            clients: ClientCache::new(),
            keys: std::sync::Mutex::new(()),
        }
    }

    /// Every persona served now, with its conversation database.
    fn served(&self) -> BTreeMap<String, PathBuf> {
        self.core
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map_or_else(
                || self.conversations.clone(),
                |core| conversation_databases(&core),
            )
    }

    fn lock_keys(&self) -> std::sync::MutexGuard<'_, ()> {
        self.keys
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lock_settings(&self) -> Result<withnav_harness::settings::SettingsLock, String> {
        withnav_harness::settings::lock(&self.config_dir).map_err(|error| error.to_string())
    }

    /// The bytes that undo a save without undoing what another writer of `config.json` did
    /// since: the file as it is now with the assistant's own keys as they were in `previous`.
    /// `None` when putting `previous` back whole loses nothing, so it returns byte for byte.
    fn settings_to_restore(&self, previous: Option<&[u8]>) -> Option<Vec<u8>> {
        let object = |bytes: &[u8]| serde_json::from_slice::<Map<String, Value>>(bytes).ok();
        let previous = previous.and_then(object);
        let mut current = object(&std::fs::read(&self.settings_path).ok()?)?;
        let others = |document: &Map<String, Value>| {
            let mut others = document.clone();
            others.retain(|key, _| !OWNED_KEYS.contains(&key.as_str()));
            others
        };
        if others(&current) == previous.as_ref().map(&others).unwrap_or_default() {
            return None;
        }
        for key in OWNED_KEYS {
            match previous.as_ref().and_then(|document| document.get(key)) {
                Some(value) => {
                    current.insert(key.to_owned(), value.clone());
                }
                None => {
                    current.remove(key);
                }
            }
        }
        serde_json::to_vec_pretty(&Value::Object(current)).ok()
    }

    /// The provider crate's view of a catalogue document: the exact bytes the runtime parses.
    fn resolved(&self, catalogue: &Value) -> Result<ModelsConfig, String> {
        let text = serde_json::to_string_pretty(catalogue)
            .map_err(|error| format!("the catalogue cannot be serialised: {error}"))?;
        ModelsConfig::parse(&text)
            .map_err(|error| format!("the runtime would refuse this catalogue: {error}"))
    }

    /// Where a save in progress records the files as they were before it.
    fn journal_path(&self) -> PathBuf {
        self.config_dir.join(".admin-save.json")
    }

    /// `config.json` with the assistant-owned keys replaced by `assignments` and every other key
    /// kept: the bytes a save installs. A file that is not a JSON object stops the save.
    fn settings_bytes(&self, assignments: &Value) -> Result<Vec<u8>, String> {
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
        serde_json::to_vec_pretty(&Value::Object(document))
            .map_err(|error| format!("the assignments cannot be serialised: {error}"))
    }

    /// A client for `provider`, with the key the runtime would use, ready to read its catalogue.
    fn client(
        &self,
        provider: &str,
        entry: &Provider,
    ) -> Result<(ModelClient, Duration), ProbeFailure> {
        let unusable = |message| ProbeFailure::new("unusable", message);
        let catalogue = self
            .resolved(&probe_catalogue(provider, entry))
            .map_err(unusable)?;
        let alias = format!("{provider}/probe");
        let resolved: ResolvedModel = catalogue
            .resolve(&alias)
            .map_err(|error| unusable(format!("this connection cannot be used: {error}")))?;
        let key = auth::resolve_key(
            &self.config_dir,
            provider,
            resolved.provider.api_key_env.as_deref(),
        )
        .map_err(|_| {
            ProbeFailure::new("no_key", format!(
                "no key is available for {provider}: store one, or set the environment variable it names"
            ))
        })?;
        let client = ModelClient::for_catalog(provider, &resolved.provider, key, &self.clients)
            .map_err(|error| unusable(format!("this connection cannot be used: {error}")))?;
        Ok((
            client,
            Duration::from_millis(resolved.provider.connect_timeout_ms.max(1)),
        ))
    }

    async fn discover_now(
        &self,
        provider: &str,
        entry: &Provider,
    ) -> Result<Vec<AnnouncedModel>, ProbeFailure> {
        let (client, budget) = self.client(provider, entry)?;
        let announced = client
            .get_json("models", budget, &CancellationToken::new())
            .await
            .map_err(|error| ProbeFailure::of(&error))?;
        let announced: Value = serde_json::from_slice(&announced)
            .map_err(|_| ProbeFailure::new("not_a_list", "the model list is not JSON".into()))?;
        if !announced
            .get("data")
            .and_then(Value::as_array)
            .is_some_and(|models| {
                models.iter().all(|model| {
                    model
                        .get("id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| !id.is_empty())
                })
            })
        {
            return Err(ProbeFailure::new(
                "not_a_list",
                "the response is not a valid model list".into(),
            ));
        }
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
                reason: None,
                elapsed_ms,
            },
            Err(failure) => AdminConnectionTest {
                provider: provider.to_owned(),
                ok: false,
                status: failure.status,
                models: None,
                error: Some(failure.message),
                reason: Some(failure.reason.to_owned()),
                elapsed_ms,
            },
        }
    }
}

impl HostAdmin {
    fn read_journal(&self) -> Result<Option<Journal>, String> {
        match std::fs::read(self.journal_path()) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|error| error.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn write_persona_files(
        &self,
        edits: &assistant_engine::ports::admin::PersonaEdits,
        committed: bool,
    ) -> Result<(), String> {
        for (id, (before, after)) in edits {
            if id.is_empty()
                || !id.bytes().all(|byte| {
                    byte.is_ascii_lowercase()
                        || byte.is_ascii_digit()
                        || matches!(byte, b'-' | b'_')
                })
            {
                return Err("invalid persona id in the administration journal".into());
            }
            write_if_changed(
                &self.personas_dir.join(format!("{id}.md")),
                if committed { after } else { before },
            )?;
        }
        Ok(())
    }
}

impl AdminEnvironment for HostAdmin {
    fn prepare_persona_edits<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
        restore: Option<&'a assistant_engine::ports::admin::PersonaEdits>,
    ) -> assistant_engine::ports::admin::PreparePersonaEdits<'a> {
        if let Some(core) = self.core.as_ref().and_then(std::sync::Weak::upgrade) {
            return Box::pin(async move {
                Ok(Box::new(
                    crate::persona_editor::PersonaEditor::new(core)
                        .prepare_model_batch(from, to, restore)
                        .await?,
                )
                    as Box<
                        dyn assistant_engine::ports::admin::PersonaEditBatch,
                    >)
            });
        }
        Box::pin(async move {
            if self
                .persona_models()
                .iter()
                .any(|persona| persona.model == from)
                || restore.is_some_and(|edits| !edits.is_empty())
            {
                return Err("the persona editor is not running".into());
            }
            Ok(Box::new(NoPersonaEdits)
                as Box<
                    dyn assistant_engine::ports::admin::PersonaEditBatch,
                >)
        })
    }

    fn install_replacement(
        &self,
        catalogue: &Value,
        assignments: &Value,
        revision: u64,
        edits: &assistant_engine::ports::admin::PersonaEdits,
    ) -> Result<StoredDocuments, String> {
        if self.read_journal()?.is_some() {
            return Err("an earlier administration save has not settled".into());
        }
        let previous = self.read_documents()?;
        for (id, (before, _)) in edits {
            if std::fs::read(self.personas_dir.join(format!("{id}.md")))
                .as_ref()
                .ok()
                != Some(before)
            {
                return Err(format!("{id}: the persona file changed"));
            }
        }
        write_journal(
            &self.journal_path(),
            &previous,
            Some(revision),
            edits.clone(),
        )?;
        if let Err(error) = self
            .install_documents(catalogue, assignments)
            .and_then(|_| self.write_persona_files(edits, true))
        {
            self.write_persona_files(edits, false)
                .and_then(|()| self.restore_documents(&previous))
                .map_err(|restore| format!("{error}; {restore}"))?;
            self.settle_documents();
            return Err(error);
        }
        Ok(previous)
    }

    fn replacement_journal_revision(&self) -> Result<Option<u64>, String> {
        Ok(self
            .read_journal()?
            .and_then(|journal| journal.replacement_revision))
    }

    fn repair_persona_edits(&self, committed: bool) -> Result<(), String> {
        if let Some(journal) = self.read_journal()? {
            self.write_persona_files(&journal.personas, committed)?;
        }
        Ok(())
    }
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

    fn validate_documents(&self, catalogue: &Value, assignments: &Value) -> Result<(), String> {
        let config = self.resolved(catalogue)?;
        // Every persona that serves conversations, with the model its definition names, if any.
        let named: BTreeMap<String, String> = self
            .persona_models()
            .into_iter()
            .map(|persona| (persona.persona, persona.model))
            .collect();
        let personas: Vec<(String, Option<String>)> = self
            .served()
            .keys()
            .map(|persona| (persona.clone(), named.get(persona).cloned()))
            .collect();
        check_assignments(&config, assignments, &personas)
    }

    fn install_documents(
        &self,
        catalogue: &Value,
        assignments: &Value,
    ) -> Result<StoredDocuments, String> {
        // Parsed exactly as the runtime parses it, and both files prepared, before anything is
        // written: a `config.json` that cannot be edited stops the save with `models.json` intact.
        self.resolved(catalogue)?;
        // Held from the read of `config.json` to its write, so a setting saved meanwhile by
        // another writer of the file is never lost.
        let _lock = self.lock_settings()?;
        let catalogue_bytes = serde_json::to_vec_pretty(catalogue)
            .map_err(|error| format!("the catalogue cannot be serialised: {error}"))?;
        let settings_bytes = self.settings_bytes(assignments)?;
        let previous = self.read_documents()?;
        // A journal already here belongs to a save that was never repaired: it holds the only copy
        // of the files from before it. It is kept as it is, never overwritten with the current
        // (unaccepted) bytes, and never removed by this call's failure paths.
        // A journal that exists but cannot be read is the same: it may be the only copy, so the
        // save stops and the file is left for the operator.
        if self.journal_path().exists() && self.interrupted_save().is_none() {
            return Err(format!(
                "{} cannot be read; it may hold the files from before an interrupted save: inspect \
                 it, restore the files from it if needed, then remove it",
                self.journal_path().display()
            ));
        }
        let journaled_here = self.interrupted_save().is_none();
        if journaled_here {
            write_journal(&self.journal_path(), &previous, None, Default::default())?;
        }
        let settle_if_ours = || {
            if journaled_here {
                self.settle_documents();
            }
        };
        if let Err(error) = write_if_changed(&self.models_path, &catalogue_bytes) {
            settle_if_ours();
            return Err(error);
        }
        if let Err(error) = write_if_changed(&self.settings_path, &settings_bytes) {
            // The first file is put back before the error returns; when even that fails the
            // journal stays, and the next start repairs both files from the database.
            return match put_back(&self.models_path, previous.catalogue.as_deref()) {
                Ok(()) => {
                    settle_if_ours();
                    Err(error)
                }
                Err(restore) => Err(format!("{error}; {restore}")),
            };
        }
        Ok(previous)
    }

    fn restore_documents(&self, previous: &StoredDocuments) -> Result<(), String> {
        put_back(&self.models_path, previous.catalogue.as_deref())?;
        let _lock = self.lock_settings()?;
        match self.settings_to_restore(previous.assignments.as_deref()) {
            Some(bytes) => write_if_changed(&self.settings_path, &bytes),
            None => put_back(&self.settings_path, previous.assignments.as_deref()),
        }
    }

    fn settle_documents(&self) {
        match std::fs::remove_file(self.journal_path()) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(%error, "the administration save journal could not be removed")
            }
        }
    }

    fn interrupted_save(&self) -> Option<StoredDocuments> {
        let bytes = std::fs::read(self.journal_path()).ok()?;
        let journal: Journal = match serde_json::from_slice(&bytes) {
            Ok(journal) => journal,
            Err(error) => {
                // Left in place for the operator: it may be the only copy of the previous files.
                tracing::error!(%error, path = %self.journal_path().display(), "the administration save journal cannot be read");
                return None;
            }
        };
        Some(StoredDocuments {
            catalogue: journal.models,
            assignments: journal.config,
        })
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
        let _keys = self.lock_keys();
        let replaced = auth::load_store(&self.config_dir)
            .map(|store| store.providers.contains_key(provider))
            .unwrap_or(false);
        auth::set_key(&self.config_dir, provider, key)
            .map_err(|error| format!("the key could not be stored: {error}"))?;
        Ok(replaced)
    }

    fn clear_key(&self, provider: &str, only: Option<&str>) -> Result<bool, String> {
        let _keys = self.lock_keys();
        if let Some(only) = only {
            let store = auth::load_store(&self.config_dir)
                .map_err(|error| format!("the key could not be cleared: {error}"))?;
            if store
                .providers
                .get(provider)
                .map(|entry| entry.api_key.as_str())
                != Some(only)
            {
                return Ok(false);
            }
        }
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
        Box::pin(async move {
            self.discover_now(provider, entry)
                .await
                .map_err(|failure| failure.message)
        })
    }

    fn test_connection<'a>(
        &'a self,
        provider: &'a str,
        entry: &'a Provider,
    ) -> Pin<Box<dyn Future<Output = AdminConnectionTest> + Send + 'a>> {
        Box::pin(self.test_connection_now(provider, entry))
    }

    fn persona_models(&self) -> Vec<PersonaModel> {
        let live = self
            .core
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .map(|core| core.live.current());
        live.as_deref()
            .unwrap_or(&self.roster)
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
        self.served()
            .values()
            .map(|path| count_pinned(path, alias))
            .sum()
    }
}

/// The context size a model's entry states, under the name its server gives it. Seen in their
/// answers, documentation or source on 2026-12-22: `context_length` (OpenRouter; OmniRoute too),
/// `context_window` (Groq, DeepSeek), `max_context_length` (Mistral), `max_model_len` (vLLM),
/// `max_input_tokens` (Anthropic; LiteLLM for the models it knows) and `meta.n_ctx` (llama.cpp, the
/// size it was started with). llama.cpp's `n_ctx_train` is what the model could take, not what the
/// server accepts, so it is never read.
fn announced_window(model: &Value) -> Option<u64> {
    [
        "/context_length",
        "/context_window",
        "/max_context_length",
        "/max_model_len",
        "/max_input_tokens",
        "/meta/n_ctx",
    ]
    .iter()
    .find_map(|name| model.pointer(name)?.as_u64().filter(|size| *size > 0))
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
                        context_window: announced_window(model),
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

/// Write `bytes` to `path` when they differ, atomically and privately; nothing otherwise.
fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Ok(existing) = std::fs::read(path)
        && existing == bytes
    {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("{} cannot be created: {error}", parent.display()))?;
    }
    crate::persona_editor::write_atomically(path, bytes)
        .map_err(|error| format!("{} cannot be written: {error}", path.display()))?;
    Ok(())
}

/// Put `path` back to `previous`: its old bytes, or no file when there was none.
fn put_back(path: &Path, previous: Option<&[u8]>) -> Result<(), String> {
    match previous {
        Some(bytes) => write_if_changed(path, bytes),
        None => match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("{} cannot be removed: {error}", path.display())),
        },
    }
}

/// The files as they were before a save, kept until the save is committed or rolled back. The
/// bytes are kept exact (a file another client wrote is not necessarily what this host would
/// write), in the private configuration directory, like the files themselves.
#[derive(serde::Serialize, serde::Deserialize)]
struct Journal {
    models: Option<Vec<u8>>,
    config: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replacement_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    personas: assistant_engine::ports::admin::PersonaEdits,
}

struct NoPersonaEdits;
impl assistant_engine::ports::admin::PersonaEditBatch for NoPersonaEdits {
    fn files(&self) -> &assistant_engine::ports::admin::PersonaEdits {
        static EMPTY: assistant_engine::ports::admin::PersonaEdits = BTreeMap::new();
        &EMPTY
    }
    fn publish(self: Box<Self>) {}
}

fn write_journal(
    path: &Path,
    previous: &StoredDocuments,
    replacement_revision: Option<u64>,
    personas: assistant_engine::ports::admin::PersonaEdits,
) -> Result<(), String> {
    let bytes = serde_json::to_vec(&Journal {
        models: previous.catalogue.clone(),
        config: previous.assignments.clone(),
        replacement_revision,
        personas,
    })
    .map_err(|error| format!("the save journal cannot be serialised: {error}"))?;
    write_if_changed(path, &bytes)
}

/// The assignments as the session runtime would resolve them, refused when it would not: every
/// agent role on a `chat` model with a variant it offers, every layer on the API it requires, and
/// for every persona the default agent present in its roster with a usable model. Each persona's
/// sessions see only its own agent and the `assistant` alias of it, so a `default_agent` naming
/// another role leaves every persona but that one unable to open a conversation.
fn check_assignments(
    config: &ModelsConfig,
    assignments: &Value,
    personas: &[(String, Option<String>)],
) -> Result<(), String> {
    use withnav_harness::assignments::{AgentModel, AssignmentResolver, Layer, LayerAssignment};
    let mut settings = withnav_harness::settings::Settings::default();
    for key in OWNED_KEYS {
        if let Some(value) = assignments.get(key) {
            settings.set_dotted(key, value.clone());
        }
    }
    let resolver = AssignmentResolver::new(config, &settings);
    let mut problems = Vec::new();
    for role in assignments
        .get("agents")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(Map::keys)
    {
        match resolver.agent_model(role, None) {
            Ok(AgentModel::Assigned(_)) | Ok(AgentModel::Unassigned) => {}
            Ok(AgentModel::Fallback(warning)) => {
                problems.push(format!("agents.{role}: {}", warning.reason));
            }
            Err(error) => problems.push(format!("agents.{role}: {error}")),
        }
    }
    for layer in [Layer::Reflex, Layer::Instinct, Layer::Metacognition] {
        if assignments
            .pointer(&format!("/layers/{}", layer.config_key()))
            .is_none()
        {
            continue;
        }
        match resolver.layer_assignment(layer) {
            Ok(LayerAssignment::Enabled(_)) => {}
            Ok(LayerAssignment::Disabled(reason)) => {
                problems.push(format!("layers.{layer}: {reason}"));
            }
            Err(error) => problems.push(format!("layers.{layer}: {error}")),
        }
    }
    // The runtime does not know this layer: the learning's own reader says whether it could run.
    let learning = assistant_core::admin::assignments::LEARNING;
    if let Some(value) = assignments.pointer(&format!("/layers/{learning}"))
        && let Err(reason) = crate::learning::assigned(config, value)
    {
        problems.push(format!("layers.{learning}: {reason}"));
    }
    let agent = crate::profile::AGENT;
    let assigned = settings.agent_assignment(agent).ok().flatten().is_some();
    for (persona, model) in personas {
        // The runtime checks the default agent only when the session's agent has a model to run
        // on; a persona with neither an assignment nor a model of its own is checked when it gets
        // one.
        if !assigned && model.is_none() {
            continue;
        }
        let records = [
            (persona.as_str(), model.as_deref(), true),
            (agent, model.as_deref(), true),
        ];
        if let Err(error) = resolver.default_agent_check(&records) {
            problems.push(format!("persona {persona}: {error}"));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "the session runtime would refuse these assignments: {}",
            problems.join("; ")
        ))
    }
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
        let conversations = conversation_databases(core);
        let mut admin = HostAdmin::new(
            core.dirs.config_dir.clone(),
            core.dirs.models_path(),
            core.dirs.personas_dir.clone(),
            (*core.live.current()).clone(),
            conversations,
        );
        admin.core = Some(std::sync::Arc::downgrade(core));
        std::sync::Arc::new(admin)
    }
}

fn conversation_databases(core: &crate::persona_host::HostCore) -> BTreeMap<String, PathBuf> {
    core.services()
        .into_iter()
        .map(|(persona, _)| {
            let database = core
                .dirs
                .data_dir
                .join("personas")
                .join(format!("{}.db", persona.id()));
            (persona.id().to_owned(), database)
        })
        .collect()
}
