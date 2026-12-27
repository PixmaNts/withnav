//! A persona asks the owner for a secret with `request_secret`. The harness holds the question
//! until he answers on the web interface; Bosco keeps the value in its vault under the asked
//! name in lower case, and the model learns that name only.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::agent::actor::AgentActor;
use withnav_harness::error::{ServerError, ToolError};
use withnav_harness::session::{Service, SessionId};
use withnav_harness::tools::secret::{REQUEST_SECRET_TOOL, RequestSecretTool};
use withnav_harness::tools::{Tool, ToolContext, ToolResult};

/// Gives a session that holds `request_secret` Bosco's words for it: the harness's speak of an
/// environment variable.
pub(crate) fn install(actor: &mut AgentActor) {
    if actor.registry.get(REQUEST_SECRET_TOOL).is_some() {
        actor.registry.register(Box::new(Asked));
    }
}

/// Why this name is not asked for, told to the model before the owner sees anything.
pub(crate) fn refusal(args: &Value) -> Option<String> {
    let name = args["name"].as_str().unwrap_or_default();
    (!crate::secrets::citable(&name.to_ascii_lowercase())).then(|| {
        "this name cannot be asked for: at most 40 characters, and not one Bosco keeps for itself"
            .to_owned()
    })
}

/// Stores the value the owner typed for the question `question` of conversation `id`, which
/// goes on.
pub(crate) async fn answer(
    service: &Service,
    config_dir: &Path,
    id: SessionId,
    question: &str,
    value: &str,
) -> Result<(), ServerError> {
    service
        .settle_secret_kept(id, question, |asked| {
            let name = asked.name.to_ascii_lowercase();
            crate::secrets::keep(config_dir, &name, value).map_err(|why| {
                tracing::warn!(%why, name, "a secret asked for was not stored");
                ServerError::SecretNotSaved
            })?;
            Ok(format!(
                "Stored in the vault as `{name}`. Cite it as {{secret:{name}}} where a setting \
                 takes a secret; you never see the value."
            ))
        })
        .await
}

struct Asked;

impl Tool for Asked {
    fn name(&self) -> &str {
        REQUEST_SECRET_TOOL
    }

    fn schema(&self) -> Value {
        json!({
            "description": "Ask the owner for a secret (an API key, a token, a password) on a dedicated input of Bosco's web interface, kept out of the conversation. The turn waits for his answer. The value goes to the vault: you never see it, you only learn that it is stored under `name` in lower case, cited as {secret:name}. Never ask for a secret with `ask` or in plain text. If he gives no answer, go on without it.",
            "parameters": {
                "type": "object",
                "properties": {
                    "name": {"type": "string", "pattern": "^[A-Z][A-Z0-9_]{1,39}$", "description": "the secret's name, e.g. OPENAI_API_KEY"},
                    "label": {"type": "string", "maxLength": 80, "description": "short human label"},
                    "reason": {"type": "string", "maxLength": 500, "description": "what it is needed for"}
                },
                "required": ["name", "label", "reason"]
            }
        })
    }

    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        // Only an invalid call is dispatched: the harness's tool says why.
        RequestSecretTool.call(args, cancel, cx)
    }
}
