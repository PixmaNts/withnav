//! The provider catalogue: connections and the model aliases they serve.
//!
//! This is the one shape of the catalogue: what the owner's page edits, what the routes carry and
//! what `config/models.json` holds, where the runtime reads the fields it knows and ignores the
//! display labels and enable flags.

use crate::api::web::Diagnostic;
use crate::canonical::pointer;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

use super::{
    MAX_BASE_URL, MAX_HEADERS, MAX_MODEL_ID, MAX_MODELS, MAX_PROVIDERS, MAX_VARIANT_BYTES,
    MAX_VARIANTS,
};

/// The request-owning keys a variant may never set: the runtime skips them, and a document that
/// declared one would silently do nothing.
pub(crate) const RESERVED_VARIANT_KEYS: &[&str] = &[
    "model",
    "messages",
    "tools",
    "tool_choice",
    "parallel_tool_calls",
    "functions",
    "function_call",
    "stream",
    "stream_options",
    "max_tokens",
    "max_completion_tokens",
    "n",
    "temperature",
];

/// How a connection reports its model list, when it reports more than the plain OpenAI shape.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CatalogFormat {
    /// OmniRoute: each model carries its effort tiers, from which variants are derived.
    Omniroute,
}

/// The wire API one model speaks.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Api {
    #[default]
    Chat,
    Fim,
    /// The typed decision endpoint (the instinct layer, the decision models).
    SystemOne,
}

impl Api {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Fim => "fim",
            Self::SystemOne => "systemone",
        }
    }
}

/// Whether a model's reasoning history is sent back to it, or dropped.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReasoningHistory {
    #[default]
    Preserve,
    Omit,
}

/// One connection: a base URL, the environment variable naming its key, extra headers and
/// timeouts. Several connections to the same product are ordinary (two proxies, two local servers).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Provider {
    /// A display name for the owner; never sent anywhere.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub base_url: String,
    /// The environment variable the runtime falls back to; the stored key always wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    /// Extra request headers. Their values never travel back to the page: it receives every name
    /// with no value, and a header it writes without one keeps the value stored.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub headers: BTreeMap<String, Option<String>>,
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_ms: u64,
    #[serde(default = "default_request_timeout")]
    pub request_timeout_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog_format: Option<CatalogFormat>,
    /// Whether this connection fronts other vendors' models under aliases of its own (OmniRoute,
    /// LiteLLM), so what it reports about an alias says nothing about the model behind it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub proxy: bool,
    /// Switched off: kept in the document, out of the runtime's sight.
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

impl Default for Provider {
    fn default() -> Self {
        Self {
            label: None,
            base_url: String::new(),
            api_key_env: None,
            headers: BTreeMap::new(),
            connect_timeout_ms: default_connect_timeout(),
            request_timeout_ms: default_request_timeout(),
            catalog_format: None,
            proxy: false,
            enabled: yes(),
        }
    }
}

impl Provider {
    /// Whether capabilities must not be guessed for this connection's aliases: it says so itself,
    /// or it reports OmniRoute's catalogue format.
    pub fn is_proxy(&self) -> bool {
        self.proxy || self.catalog_format == Some(CatalogFormat::Omniroute)
    }
}

/// The timeouts the runtime applies when a connection states none.
fn default_connect_timeout() -> u64 {
    5_000
}

fn default_request_timeout() -> u64 {
    600_000
}

/// One model alias: what a persona, a role or a workflow names, and the upstream identity behind it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// The connection this alias goes through.
    pub provider: String,
    /// The upstream id, verbatim: `combo/claude-opus-5-5` through a proxy is an ordinary id.
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default)]
    pub api: Api,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_message_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_tools: Option<bool>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub capability_sources: BTreeMap<Capability, CapabilitySource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supports_parallel_tool_calls: Option<bool>,
    /// Whether the model accepts image input; an explicit `false` wins over discovery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_variant: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variants: Option<BTreeMap<String, Map<String, Value>>>,
    #[serde(default)]
    pub reasoning_history: ReasoningHistory,
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            provider: String::new(),
            model: String::new(),
            label: None,
            api: Api::default(),
            context_window: None,
            max_input_tokens: None,
            max_message_tokens: None,
            max_output_tokens: None,
            supports_tools: None,
            capability_sources: BTreeMap::new(),
            supports_parallel_tool_calls: None,
            images: None,
            thinking: None,
            default_variant: None,
            variants: None,
            reasoning_history: ReasoningHistory::default(),
            enabled: yes(),
        }
    }
}

impl Model {
    /// The alias the runtime resolves: `gateway/upstream-id`.
    pub fn alias(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    ContextWindow,
    MaxOutputTokens,
    SupportsTools,
    Images,
    Thinking,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilitySource {
    Provider,
    ModelsDev,
    Owner,
    Unknown,
}

/// The whole catalogue document.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalogue {
    pub providers: BTreeMap<String, Provider>,
    pub models: Vec<Model>,
}

fn diag(code: &'static str, path: String, message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        code: code.to_owned(),
        path,
        step_id: None,
        message: message.into(),
    }
}

fn has_control(text: &str) -> bool {
    text.chars().any(|c| c.is_control())
}

/// Whether `name` can be a gateway segment: nonempty, no slash, no whitespace or control.
pub(crate) fn valid_gateway(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// Whether `id` can be an upstream model id: nonempty, no whitespace or control. Slashes are
/// ordinary, because a proxy's ids have them.
pub(crate) fn valid_upstream_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_MODEL_ID
        && !id.chars().any(char::is_whitespace)
        && !has_control(id)
}

fn valid_env_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    match bytes.next() {
        Some(first) if first.is_ascii_alphabetic() || first == b'_' => {}
        _ => return false,
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn valid_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Whether `url` is an absolute http(s) URL with a host and no embedded credentials: a key travels
/// in a header, never in the URL, so userinfo there is refused rather than silently sent.
pub(crate) fn valid_base_url(url: &str) -> bool {
    if url.len() > MAX_BASE_URL || url.trim() != url || has_control(url) || url.contains(' ') {
        return false;
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or_default();
    !authority.is_empty() && !authority.contains('@')
}

impl Catalogue {
    /// Every rule the runtime would otherwise discover later, at the pointer of the culprit.
    pub fn validate(&self) -> Vec<Diagnostic> {
        let mut errors = Vec::new();
        if self.providers.len() > MAX_PROVIDERS {
            errors.push(diag(
                "admin_too_many_providers",
                "/providers".into(),
                format!("at most {MAX_PROVIDERS} connections"),
            ));
        }
        if self.models.len() > MAX_MODELS {
            errors.push(diag(
                "admin_too_many_models",
                "/models".into(),
                format!("at most {MAX_MODELS} models"),
            ));
        }
        for (name, provider) in &self.providers {
            let base = pointer("/providers", name);
            if !valid_gateway(name) {
                errors.push(diag(
                    "invalid_provider_name",
                    base.clone(),
                    "a connection name is one segment: no slash, no whitespace",
                ));
            }
            if !valid_base_url(&provider.base_url) {
                errors.push(diag(
                    "invalid_base_url",
                    pointer(&base, "base_url"),
                    "expected an absolute http or https URL with a host and no credentials in it",
                ));
            }
            if let Some(env) = &provider.api_key_env
                && !valid_env_name(env)
            {
                errors.push(diag(
                    "invalid_key_env",
                    pointer(&base, "api_key_env"),
                    "an environment variable name: letters, digits and _, not starting with a digit",
                ));
            }
            if provider.headers.len() > MAX_HEADERS {
                errors.push(diag(
                    "admin_too_many_headers",
                    pointer(&base, "headers"),
                    format!("at most {MAX_HEADERS} headers"),
                ));
            }
            let mut names = BTreeSet::new();
            for (header, value) in &provider.headers {
                if !names.insert(header.to_ascii_lowercase()) {
                    errors.push(diag(
                        "duplicate_header_name",
                        pointer(&pointer(&base, "headers"), header),
                        "header names ignore case: this one is stated twice",
                    ));
                }
                if !valid_header_name(header) {
                    errors.push(diag(
                        "invalid_header_name",
                        pointer(&pointer(&base, "headers"), header),
                        "a header name is letters, digits, - and _",
                    ));
                }
                let path = pointer(&pointer(&base, "headers"), header);
                match value {
                    // Nothing stored for `keep_headers` to take: saving would drop it unsaid.
                    None => errors.push(diag(
                        "unknown_kept_header",
                        path,
                        "no stored value for this header: enter it again or remove it",
                    )),
                    Some(value) if value.len() > 4_096 || has_control(value) => errors.push(diag(
                        "invalid_header_value",
                        path,
                        "a header value holds no control character and at most 4096 bytes",
                    )),
                    Some(_) => {}
                }
            }
            if !(1..=120_000).contains(&provider.connect_timeout_ms) {
                errors.push(diag(
                    "invalid_timeout",
                    pointer(&base, "connect_timeout_ms"),
                    "a connect timeout is 1 to 120000 ms",
                ));
            }
            if !(1..=3_600_000).contains(&provider.request_timeout_ms) {
                errors.push(diag(
                    "invalid_timeout",
                    pointer(&base, "request_timeout_ms"),
                    "a request timeout is 1 to 3600000 ms",
                ));
            }
        }
        let mut seen = BTreeSet::new();
        for (index, model) in self.models.iter().enumerate() {
            let base = format!("/models/{index}");
            if !valid_gateway(&model.provider) {
                errors.push(diag(
                    "invalid_provider_name",
                    pointer(&base, "provider"),
                    "a model names the connection it goes through",
                ));
            } else if !self.providers.contains_key(&model.provider) {
                errors.push(diag(
                    "unknown_provider",
                    pointer(&base, "provider"),
                    format!("no connection {}", model.provider),
                ));
            }
            if !valid_upstream_id(&model.model) {
                errors.push(diag(
                    "invalid_model_id",
                    pointer(&base, "model"),
                    format!("a model id is 1 to {MAX_MODEL_ID} characters, no whitespace"),
                ));
            }
            if !seen.insert(model.alias()) {
                errors.push(diag(
                    "duplicate_model",
                    base.clone(),
                    format!("{} is declared twice", model.alias()),
                ));
            }
            if let Some(tokens) = model.max_input_tokens
                && let Some(window) = model.context_window
                && tokens > window
            {
                errors.push(diag(
                    "invalid_context",
                    pointer(&base, "max_input_tokens"),
                    "the input bound cannot exceed the context window",
                ));
            }
            if let Some(tokens) = model.max_output_tokens
                && let Some(window) = model.context_window
                && tokens > window
            {
                errors.push(diag(
                    "invalid_context",
                    pointer(&base, "max_output_tokens"),
                    "the output bound cannot exceed the context window",
                ));
            }
            if let Some(variants) = &model.variants {
                if variants.len() > MAX_VARIANTS {
                    errors.push(diag(
                        "admin_too_many_variants",
                        pointer(&base, "variants"),
                        format!("at most {MAX_VARIANTS} variants"),
                    ));
                }
                for (name, variant) in variants {
                    let variant_path = pointer(&pointer(&base, "variants"), name);
                    if name.is_empty() || name.len() > 40 || name.trim() != name {
                        errors.push(diag(
                            "invalid_variant_name",
                            variant_path.clone(),
                            "a variant name is 1 to 40 characters, without surrounding spaces",
                        ));
                    }
                    for key in variant.keys() {
                        if RESERVED_VARIANT_KEYS.contains(&key.as_str()) {
                            errors.push(diag(
                                "reserved_variant_key",
                                pointer(&variant_path, key),
                                format!("a variant never sets {key}: the request owns it"),
                            ));
                        }
                    }
                    if serde_json::to_string(variant)
                        .is_ok_and(|text| text.len() > MAX_VARIANT_BYTES)
                    {
                        errors.push(diag(
                            "variant_too_large",
                            variant_path,
                            format!("a variant takes at most {MAX_VARIANT_BYTES} bytes"),
                        ));
                    }
                }
                if let Some(default) = &model.default_variant
                    && !variants.contains_key(default)
                {
                    errors.push(diag(
                        "unknown_default_variant",
                        pointer(&base, "default_variant"),
                        format!("no variant {default} on this model"),
                    ));
                }
            } else if model.default_variant.is_some()
                // A connection that reads its catalogue reports the effort tiers itself: the
                // runtime checks the default against them once they are known, and so does not
                // refuse it here. Refusing it would leave a working home's files unimported.
                && self
                    .providers
                    .get(&model.provider)
                    .is_none_or(|provider| provider.catalog_format.is_none())
            {
                errors.push(diag(
                    "unknown_default_variant",
                    pointer(&base, "default_variant"),
                    "this model declares no variants",
                ));
            }
        }
        errors
    }

    /// Gives every header stated without a value the one `stored` holds under the same
    /// connection and name.
    pub fn keep_headers(&mut self, stored: &Self) {
        for (name, provider) in &mut self.providers {
            let Some(stored) = stored.providers.get(name) else {
                continue;
            };
            for (header, value) in &mut provider.headers {
                if value.is_none() {
                    *value = stored.headers.get(header).cloned().flatten();
                }
            }
        }
    }

    /// Takes every header value out, before the document is shown.
    pub fn redact_headers(&mut self) {
        for provider in self.providers.values_mut() {
            provider
                .headers
                .values_mut()
                .for_each(|value| *value = None);
        }
    }

    /// The enabled aliases, for the assignment checks.
    pub(crate) fn enabled_aliases(&self) -> BTreeSet<String> {
        self.models
            .iter()
            .filter(|model| self.serves(model))
            .map(Model::alias)
            .collect()
    }

    /// Whether `model` is enabled, on an enabled connection.
    pub fn serves(&self, model: &Model) -> bool {
        model.enabled
            && self
                .providers
                .get(&model.provider)
                .is_some_and(|provider| provider.enabled)
    }

    /// Whether `alias` is declared, enabled on an enabled connection, and speaks `api`.
    pub fn usable_as(&self, alias: &str, api: Api) -> bool {
        self.models
            .iter()
            .any(|model| model.alias() == alias && model.api == api && self.serves(model))
    }
}
