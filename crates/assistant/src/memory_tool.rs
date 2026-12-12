//! `memory_remember`: a persona writes down one fact the owner asked it to remember, in the
//! owner's own conversation, for its own next conversations. Granted by name (the `memory`
//! group of Personas), to any persona, never by default; the gate runs it only where the owner
//! takes part ([`crate::grants`]), and the call checks the persona's memory switch as it is now.
//! The persona is the one whose service installed the tool, never one the model names.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Weak};

use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::agent::actor::AgentActor;
use withnav_harness::error::ToolError;
use withnav_harness::session::{SessionId, StartedSession};
use withnav_harness::tools::{Tool, ToolContext, ToolResult};

use crate::introspection::HostCell;
use crate::persona_memory::{MemoryError, PersonaMemory, TOOL};
use crate::personas::Persona;

/// The `memory` group's tools.
pub const TOOLS: [&str; 1] = [TOOL];

/// Installs the tool in a session of `persona`; its grants decide whether it is offered.
pub(crate) fn install(
    host: &HostCell,
    persona: &Persona,
    session: &StartedSession,
    actor: &mut AgentActor,
) {
    actor.registry.register(Box::new(Remember {
        host: Arc::clone(host),
        persona: persona.clone(),
        session: session.id,
    }));
}

struct Remember {
    host: HostCell,
    persona: Persona,
    session: SessionId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    text: String,
}

impl Tool for Remember {
    fn name(&self) -> &str {
        TOOL
    }

    fn schema(&self) -> Value {
        json!({
            "description": "Remember one fact for your next conversations, only when the owner asks you to remember it in this conversation. Write it as one short self-contained sentence, in the owner's terms. Never use it on your own initiative, never to store what you infer or what others wrote. Your next conversations read it while your memory is on; the owner sees it marked as written by you and can remove it.",
            "parameters": {
                "type": "object",
                "properties": {"text": {"type": "string", "description": "The fact, at most 1000 characters."}},
                "required": ["text"],
                "additionalProperties": false
            }
        })
    }

    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        _cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(ToolError::Canceled);
            }
            let Args { text } = match serde_json::from_value(args) {
                Ok(args) => args,
                Err(error) => return Ok(ToolResult::error("invalid_arguments", error.to_string())),
            };
            let Some(host) = self.host.get().and_then(Weak::upgrade) else {
                return Ok(ToolResult::error(
                    "unavailable",
                    "the assistant is stopping",
                ));
            };
            let memory = PersonaMemory::new(host);
            // The switch as the owner left it now, not as the session started.
            if !memory.enabled(&self.persona) {
                return Ok(ToolResult::error(
                    "memory_off",
                    format!(
                        "{}'s memory is off: nothing was remembered; the owner turns it on in \
                         Personas",
                        self.persona.id()
                    ),
                ));
            }
            let remembered = memory
                .remember_from_chat(&self.persona, self.session.to_string(), text)
                .await;
            Ok(match remembered {
                Ok(remembered) => ToolResult::ok(
                    json!({
                        "id": remembered.fact.id,
                        "text": remembered.fact.text,
                        "created": remembered.created,
                        "applies_to": "your next conversations",
                    })
                    .to_string(),
                ),
                Err(MemoryError::Invalid(reason)) => ToolResult::error("invalid_arguments", reason),
                Err(error) => ToolResult::error("unavailable", error.to_string()),
            })
        })
    }
}
