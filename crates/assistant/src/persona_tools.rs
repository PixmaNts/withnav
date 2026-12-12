//! The engine's MCP tools port over the running persona services: what a workflow's persona may
//! call now, and one call of it through that persona's own service
//! ([`crate::persona_host::PersonaHost::call_mcp_tool`]).
//!
//! The port holds the host weakly: the engine outlives nothing it is given, and the host's
//! services (whose hooks hold the engine) never keep themselves alive through it. Once the host
//! is gone every tool is unknown and every call is refused before anything is sent.
//!
//! A tool is described only when the persona's service admits exactly one tool of that name on
//! that server, under an unambiguous wire name, and the persona is granted it now (by that wire
//! name, or its whole server). The call itself checks everything again, live, and runs only on
//! a written `allow` rule. Every call is reported as non-idempotent: nothing about a tool's
//! effects is inferred from its name or metadata.

use std::sync::{Arc, Weak};

use assistant_engine::Permit;
use assistant_engine::ports::actuator::{Actuator, ActuatorFuture, EffectClass, EffectOutcome};
use assistant_engine::ports::tools::{
    PersonaTools, ToolAnswer, ToolDescription, ToolFailure, ToolRequest,
};
use tokio_util::sync::CancellationToken;
use withnav_harness::mcp::DirectOutcome;
use withnav_harness::session::{AdmittedMcpTool, UnattendedRefusal};

use crate::persona_host::{GrantedMcpTool, HostCore, PersonaHost};
use crate::personas::Persona;

/// The port the host gives the engine ([`assistant_engine::Engine::set_tools`]).
pub(crate) struct HostTools {
    core: Weak<HostCore>,
}

impl HostTools {
    pub(crate) fn new(core: &Arc<HostCore>) -> Arc<Self> {
        Arc::new(Self {
            core: Arc::downgrade(core),
        })
    }
}

/// The persona `id` and the tool `name` of `server` its service admits and it is granted now.
fn granted(
    core: &HostCore,
    id: &str,
    server: &str,
    name: &str,
) -> Option<(Persona, AdmittedMcpTool)> {
    let persona = core.live.current().persona(id)?.clone();
    let admitted = core
        .services
        .get(&persona)?
        .admitted_mcp_tool(server, name)?;
    let names = core.grants.granted(&persona).ok()?;
    let servers = core.grants.whole_servers(&persona).ok()?;
    (names.contains(&admitted.wire) || servers.contains(server)).then_some((persona, admitted))
}

/// What the engine records of a refusal: why nothing was sent, without server text.
fn refusal(refusal: &UnattendedRefusal) -> String {
    match refusal {
        UnattendedRefusal::NotAdmitted => "the persona's service does not admit this tool".into(),
        UnattendedRefusal::OutsideCeiling => "the persona's tool ceiling does not hold it".into(),
        UnattendedRefusal::Gated(reason) => reason.clone(),
        UnattendedRefusal::InvalidArguments(reason) => (*reason).into(),
        UnattendedRefusal::RulesUnavailable => "the permission rules could not be read".into(),
        UnattendedRefusal::Denied(message) => message.clone(),
        UnattendedRefusal::NotAllowed(reason) => {
            format!("no written allow rule covers this call: {reason}")
        }
        UnattendedRefusal::Unavailable => "the MCP server is not connected".into(),
    }
}

impl Actuator for HostTools {
    type Request = ToolRequest;
    type Response = ToolAnswer;
    type Error = ToolFailure;

    fn effect_class(&self, _: &ToolRequest) -> EffectClass {
        EffectClass::NonIdempotent
    }

    fn perform(
        &self,
        permit: Permit,
        request: ToolRequest,
    ) -> ActuatorFuture<'_, ToolAnswer, ToolFailure> {
        Box::pin(async move {
            let refused = |reason: &str| EffectOutcome::Failed(ToolFailure::Refused(reason.into()));
            let Some(core) = self.core.upgrade() else {
                return refused("the assistant's personas are stopped");
            };
            let Some((persona, admitted)) =
                granted(&core, &request.persona, &request.server, &request.name)
            else {
                return refused("the persona may not call this tool now");
            };
            let host = PersonaHost::from_core(core);
            let cancel = CancellationToken::new();
            let call = host.call_mcp_tool(
                &persona,
                &request.requester,
                GrantedMcpTool {
                    server: &request.server,
                    tool: &request.name,
                    wire: &admitted.wire,
                },
                request.arguments,
                &cancel,
            );
            tokio::pin!(call);
            let outcome = tokio::select! {
                outcome = &mut call => outcome,
                () = tokio::time::sleep(request.timeout) => {
                    // Interrupting lets the harness tell the server to drop the request; the
                    // outcome stays unknown.
                    cancel.cancel();
                    call.await
                }
            };
            // The permit was this call's: spent once it is over.
            drop(permit);
            match outcome {
                Ok(DirectOutcome::Answered {
                    structured,
                    is_error,
                    ..
                }) => EffectOutcome::Succeeded(ToolAnswer {
                    structured,
                    is_error,
                }),
                Ok(DirectOutcome::Rejected(code)) => {
                    EffectOutcome::Failed(ToolFailure::Rejected(code))
                }
                Ok(DirectOutcome::NotSent) => refused("the MCP server is not connected"),
                Ok(DirectOutcome::Unknown(_)) => EffectOutcome::InDoubt,
                Err(reason) => EffectOutcome::Failed(ToolFailure::Refused(refusal(&reason))),
            }
        })
    }
}

impl PersonaTools for HostTools {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        let core = self.core.upgrade()?;
        let (_, admitted) = granted(&core, persona, server, name)?;
        Some(ToolDescription {
            input_schema: Some(admitted.input_schema),
        })
    }
}
