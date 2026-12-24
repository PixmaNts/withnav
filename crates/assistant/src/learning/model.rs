//! The one call that reads a conversation: no tool, no history, a bound on what comes back, and
//! what it cost. It runs on the `learning` layer's model, else on the persona's own.

use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::assignments::{AgentModel, AssignedModel, AssignmentResolver};
use withnav_harness::provider::catalog::{ModelCatalog, resolve_chat};
use withnav_harness::provider::client::ModelClient;
use withnav_harness::provider::config::ModelsConfig;
use withnav_harness::provider::openai::{ChatMessage, ChatRequest, StreamOptions, UserProvenance};
use withnav_harness::settings::{AssignmentVariant, Settings};

use crate::persona_editor::PersonaEditor;
use crate::persona_host::HostCore;
use crate::personas::Persona;

/// Thinking included; the answer itself is a few hundred tokens.
const MAX_OUTPUT_TOKENS: u64 = 4000;
const TIMEOUT: Duration = Duration::from_secs(120);

/// Why a reading gave nothing, as the owner is told ([`super::ledger::LearningFault`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Fault {
    NoModel,
    Provider,
    Timeout,
    Malformed,
    /// The owner switched the learning off meanwhile: no fault, and never told as one.
    Stopped,
}

impl Fault {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::NoModel => "no_model",
            Self::Provider => "provider",
            Self::Timeout => "timeout",
            Self::Malformed => "malformed",
            Self::Stopped => "stopped",
        }
    }
}

pub(super) struct Answer {
    pub text: Result<String, Fault>,
    pub model: String,
    /// What was read and written, in tokens, when the provider says it.
    pub tokens: Option<(u64, u64)>,
}

/// The conversation model `value`, an assignment as `config.json` holds one, names. Without a
/// variant of its own it runs on the lightest effort the model offers: reading a conversation asks
/// for little.
pub(crate) fn assigned(models: &ModelsConfig, value: &Value) -> Result<AssignedModel, String> {
    // An agent's assignment has no short form, a layer's has.
    let value = match value {
        Value::String(model) => json!({ "model": model }),
        value => value.clone(),
    };
    let role = assistant_core::admin::assignments::LEARNING;
    let mut settings = Settings::default();
    settings.set_dotted(&format!("agents.{role}"), value);
    match AssignmentResolver::new(models, &settings).agent_model(role, None)? {
        AgentModel::Assigned(mut model) => {
            model.prefer_low = model.variant_choice == AssignmentVariant::Default;
            Ok(*model)
        }
        AgentModel::Unassigned => Err("no model".into()),
        AgentModel::Fallback(warning) => Err(warning.reason),
    }
}

/// The model that reads `persona`'s conversations now.
fn chosen(core: &std::sync::Arc<HostCore>, persona: &Persona) -> Result<AssignedModel, String> {
    let dirs = &core.dirs;
    let models = ModelsConfig::load(&dirs.models_path()).map_err(|e| e.to_string())?;
    let settings = withnav_harness::settings::load(&dirs.config_dir).map_err(|e| e.to_string())?;
    let roster = core.live.current();
    let definition = roster.definition(persona).ok_or("no such persona")?;
    let layer = format!("layers.{}", assistant_core::admin::assignments::LEARNING);
    if let Some(value) = settings
        .get_dotted(&layer)
        .filter(|_| !definition.only_model)
    {
        return assigned(&models, value);
    }
    let own = PersonaEditor::new(std::sync::Arc::clone(core))
        .model_view(persona, definition)
        .effective
        .ok_or("no model is assigned")?;
    assigned(&models, &Value::String(own))
}

/// Asks the model that reads `persona`'s conversations, once. Never retried here; dropped as soon
/// as `stops` changes, the request with it.
pub(super) async fn ask(
    core: &std::sync::Arc<HostCore>,
    persona: &Persona,
    system: String,
    input: String,
    mut stops: tokio::sync::watch::Receiver<u64>,
) -> Answer {
    let assigned = match chosen(core, persona) {
        Ok(assigned) => assigned,
        Err(error) => {
            tracing::warn!(%error, "no model to read a conversation with");
            return Answer {
                text: Err(Fault::NoModel),
                model: String::new(),
                tokens: None,
            };
        }
    };
    let mut answer = Answer {
        text: Err(Fault::Timeout),
        model: assigned.name.to_string(),
        tokens: None,
    };
    let call = call(core, persona, &assigned, system, input);
    let called = tokio::select! {
        called = tokio::time::timeout(TIMEOUT, call) => called,
        _ = stops.changed() => Ok(Err(Fault::Stopped)),
    };
    match called {
        Err(_) => {}
        Ok(Err(fault)) => answer.text = Err(fault),
        Ok(Ok(message)) => {
            answer.tokens = message
                .usage
                .map(|usage| (usage.prompt_tokens, usage.completion_tokens));
            answer.text = match message.finish_reason.as_deref() {
                Some("stop") if message.tool_calls.is_empty() => Ok(message.text),
                _ => Err(Fault::Malformed),
            };
        }
    }
    answer
}

async fn call(
    core: &HostCore,
    persona: &Persona,
    assigned: &AssignedModel,
    system: String,
    input: String,
) -> Result<withnav_harness::provider::AssistantMessage, Fault> {
    let config_dir = &core.dirs.config_dir;
    let resolved = &assigned.resolved;
    let key = withnav_harness::provider::auth::resolve_key(
        config_dir,
        &resolved.provider_name,
        resolved.provider.api_key_env.as_deref(),
    )
    .map_err(|_| Fault::NoModel)?;
    let clients = core.gated_cache(persona);
    let client = ModelClient::new(
        &resolved.provider_name,
        &resolved.provider,
        key.clone(),
        &clients,
    )
    .map_err(|_| Fault::NoModel)?;
    let catalog = ModelCatalog::new(Some(core.dirs.data_dir.clone()));
    let chat = resolve_chat(&catalog, resolved, &key, &clients)
        .await
        .map_err(|_| Fault::NoModel)?;
    let variant = withnav_harness::layers::chat_variant(assigned, &chat).map_err(|error| {
        tracing::warn!(%error, "the learning's model has no such variant");
        Fault::NoModel
    })?;
    let limit = resolved
        .model
        .max_output_tokens
        .filter(|limit| *limit > 0)
        .map_or(MAX_OUTPUT_TOKENS, |limit| limit.min(MAX_OUTPUT_TOKENS));
    let request = ChatRequest {
        model: resolved.model.model.clone(),
        messages: vec![
            ChatMessage::System { content: system },
            ChatMessage::User {
                // Material to read, not the owner speaking to this model.
                provenance: UserProvenance::Navigator,
                content: input,
                images: Vec::new(),
            },
        ],
        tools: Vec::new(),
        stream: true,
        stream_options: Some(StreamOptions {
            include_usage: true,
        }),
        max_tokens: Some(limit),
        temperature: None,
        extra: Default::default(),
        images: Default::default(),
    };
    client
        .chat(
            request,
            variant.as_ref(),
            &CancellationToken::new(),
            &mut |_| {},
        )
        .await
        .map_err(|_| {
            // The provider's message may quote anything: only that it failed is said.
            tracing::warn!(model = %assigned.name, "the reading of a conversation failed");
            Fault::Provider
        })
}
