//! Asking a connection for its list of models: the test of a connection, and the discovery of what
//! it announces, whose last listing is kept in `data/discovery.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use bosco_core::admin::{Catalogue, Model, Provider};
use bosco_core::api::admin::{AdminConnectionTest, AdminDiscoveredModel, AdminDiscovery};
use bosco_core::time::instant;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use withnav_harness::provider::auth;
use withnav_harness::provider::client::ModelClient;
use withnav_harness::provider::error::ProviderError;

use super::files::Documents;
use super::{AdminError, HostAdmin, runtime};

/// What was announced by a connection: at its last listing, and before but not since. An id it
/// never listed is in neither: some connections answer for models they do not announce.
#[derive(Default, Deserialize, Serialize)]
pub(super) struct Seen {
    ids: BTreeSet<String>,
    pub(super) lost: BTreeSet<String>,
}

/// One model a connection announces.
struct Announced {
    id: String,
    context_window: Option<u64>,
    max_output_tokens: Option<u64>,
    supports_tools: bool,
    effort_tiers: Vec<String>,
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

impl HostAdmin {
    /// One connectivity probe: the model list is requested, nothing is stored.
    pub async fn test_connection(&self, id: &str) -> Result<AdminConnectionTest, AdminError> {
        let provider = self.provider(id)?;
        let started = Instant::now();
        let listed = self.listed(id, &provider).await;
        let mut test = AdminConnectionTest {
            provider: id.to_owned(),
            ok: false,
            status: None,
            models: None,
            error: None,
            reason: None,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        };
        match listed {
            Ok(models) => {
                test.ok = true;
                test.status = Some(200);
                test.models = Some(models.len());
            }
            Err(failure) => {
                test.status = failure.status;
                test.error = Some(failure.message);
                test.reason = Some(failure.reason.to_owned());
            }
        }
        Ok(test)
    }

    /// What one connection announces; only a successful listing is remembered.
    pub async fn discover(&self, id: &str) -> Result<AdminDiscovery, AdminError> {
        let provider = self.provider(id)?;
        let announced = self
            .listed(id, &provider)
            .await
            .map_err(|failure| AdminError::Unreachable(failure.message))?;
        let catalogue = self.read()?.catalogue;
        let declared: BTreeSet<String> = catalogue.models.iter().map(Model::alias).collect();
        let (new, gone) = self.remember(id, announced.iter().map(|m| m.id.clone()).collect())?;
        // The document decides, never the connection's id: an id is a free label, and OpenRouter's
        // own listing is authoritative metadata, unlike an alias on a proxy.
        let proxy = provider.is_proxy();
        let models = announced
            .into_iter()
            .map(|model| discovered(model, proxy, |m| declared.contains(&format!("{id}/{m}"))))
            .collect();
        let now = std::time::SystemTime::now();
        Ok(AdminDiscovery {
            provider: id.to_owned(),
            models,
            new,
            gone,
            fetched_at: Some(instant::text_or_empty(millis(now))),
        })
    }

    fn provider(&self, id: &str) -> Result<Provider, AdminError> {
        let mut providers = self.read()?.catalogue.providers;
        providers.remove(id).ok_or(AdminError::Missing)
    }

    /// A client for the connection, with the key the runtime would use, and its connect budget.
    fn client(
        &self,
        id: &str,
        provider: &Provider,
    ) -> Result<(ModelClient, Duration), ProbeFailure> {
        let unusable = |message| ProbeFailure::new("unusable", message);
        let catalogue = runtime::parsed(&probe_documents(id, provider)).map_err(unusable)?;
        let resolved = catalogue
            .resolve(&format!("{id}/probe"))
            .map_err(|error| unusable(format!("this connection cannot be used: {error}")))?;
        let environment = resolved.provider.api_key_env.as_deref();
        let key = auth::resolve_key(&self.dirs.config_dir, id, environment).map_err(|_| {
            ProbeFailure::new("no_key", format!(
                "no key is available for {id}: store one, or set the environment variable it names"
            ))
        })?;
        let client = ModelClient::for_catalog(id, &resolved.provider, key, &self.clients)
            .map_err(|error| unusable(format!("this connection cannot be used: {error}")))?;
        let budget = Duration::from_millis(resolved.provider.connect_timeout_ms.max(1));
        Ok((client, budget))
    }

    async fn listed(&self, id: &str, provider: &Provider) -> Result<Vec<Announced>, ProbeFailure> {
        let (client, budget) = self.client(id, provider)?;
        let body = client
            .get_json("models", budget, &CancellationToken::new())
            .await
            .map_err(|error| ProbeFailure::of(&error))?;
        let body: Value = serde_json::from_slice(&body)
            .map_err(|_| ProbeFailure::new("not_a_list", "the model list is not JSON".into()))?;
        announced_models(&body).ok_or_else(|| {
            ProbeFailure::new(
                "not_a_list",
                "the response is not a valid model list".into(),
            )
        })
    }

    pub(super) fn seen(&self) -> BTreeMap<String, Seen> {
        // A file that cannot be read compares as "nothing seen": the next listing replaces it.
        std::fs::read(self.dirs.data_dir.join("discovery.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    /// Keeps the listing of `id`; returns what is new in it and what left it.
    fn remember(
        &self,
        id: &str,
        ids: BTreeSet<String>,
    ) -> Result<(Vec<String>, Vec<String>), AdminError> {
        let mut seen = self.seen();
        let last = seen.remove(id).unwrap_or_default();
        let new = ids.difference(&last.ids).cloned().collect();
        let gone = last.ids.difference(&ids).cloned().collect();
        let lost = last.lost.union(&last.ids);
        let lost = lost
            .filter(|model| !ids.contains(*model))
            .cloned()
            .collect();
        seen.insert(id.to_owned(), Seen { ids, lost });
        let file = self.dirs.data_dir.join("discovery.json");
        let bytes = serde_json::to_vec(&seen).map_err(|error| error.to_string())?;
        crate::private_file::write_atomically(&file, &bytes)
            .map_err(|error| format!("{} cannot be written: {error}", file.display()))?;
        Ok((new, gone))
    }
}

pub(super) fn millis(at: std::time::SystemTime) -> i64 {
    let since = at.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
}

/// A one-connection catalogue with one synthetic alias, so a probe has an identity to resolve
/// through the runtime's own parser; nothing of it is ever stored.
fn probe_documents(id: &str, provider: &Provider) -> Documents {
    let provider = Provider {
        enabled: true,
        ..provider.clone()
    };
    let probe = Model {
        provider: id.to_owned(),
        model: "probe".to_owned(),
        ..Model::default()
    };
    Documents {
        catalogue: Catalogue {
            providers: BTreeMap::from([(id.to_owned(), provider)]),
            models: vec![probe],
        },
        ..Documents::default()
    }
}

fn discovered(
    model: Announced,
    proxy: bool,
    declared: impl Fn(&str) -> bool,
) -> AdminDiscoveredModel {
    let id = model.id;
    let prefix = id.split_once('/').or_else(|| id.split_once('-'));
    AdminDiscoveredModel {
        declared: declared(&id),
        prefix: prefix.map_or_else(|| id.clone(), |(prefix, _)| prefix.to_owned()),
        context_window: model.context_window.filter(|_| !proxy),
        proxy_context_window: model.context_window.filter(|_| proxy),
        max_output_tokens: model.max_output_tokens.filter(|_| !proxy),
        supports_tools: !proxy && model.supports_tools,
        effort_tiers: if proxy { vec![] } else { model.effort_tiers },
        id,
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

/// `None` for an answer that is not a list of models, each with an id.
fn announced_models(body: &Value) -> Option<Vec<Announced>> {
    let models = body.get("data")?.as_array()?;
    models
        .iter()
        .map(|model| {
            let id = model.get("id")?.as_str().filter(|id| !id.is_empty())?;
            let strings = |value: Option<&Value>| {
                let list = value.and_then(Value::as_array).into_iter().flatten();
                list.filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            };
            Some(Announced {
                id: id.to_owned(),
                context_window: announced_window(model),
                max_output_tokens: model
                    .pointer("/top_provider/max_completion_tokens")
                    .or_else(|| model.get("max_output_tokens"))
                    .and_then(Value::as_u64),
                supports_tools: strings(model.get("supported_parameters"))
                    .iter()
                    .any(|parameter| parameter == "tools"),
                effort_tiers: strings(model.pointer("/capabilities/effort_tiers")),
            })
        })
        .collect()
}
