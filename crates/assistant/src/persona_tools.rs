//! The engine's MCP tools port over the running persona services: what a workflow's persona may
//! call now, and one call of it through that persona's own service
//! ([`crate::persona_host::PersonaHost::call_mcp_tool`]).
//!
//! The port holds the host weakly: the engine outlives nothing it is given, and the host's
//! services (whose hooks hold the engine) never keep themselves alive through it. Once the host
//! is gone every tool is unknown and every call is refused before anything is sent.
//!
//! A tool is described only when the persona's service admits exactly one tool of that name on
//! that server, under an unambiguous wire name, and the persona is granted it now: that exact
//! (server, tool) pair or its whole server in the definition in effect, and its wire name by
//! the grants the service's gate reads. The call itself checks everything again, live, and runs
//! only on a written `allow` rule. Every call is reported as non-idempotent: nothing about a
//! tool's effects is inferred from its name or metadata.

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

/// What the host finds of persona `id`'s tool `name` of `server` now.
enum Lookup {
    /// Granted, by the exact pair or the whole server, and admitted by the persona's service.
    Granted(Persona, AdmittedMcpTool),
    /// The persona's definition or grants do not grant this exact tool now.
    NotGranted,
    /// Granted, but its service does not offer it now (its server is not ready, or gone).
    NotAdmitted(Persona),
}

fn lookup(core: &HostCore, id: &str, server: &str, name: &str) -> Lookup {
    let roster = core.live.current();
    let Some(persona) = roster.persona(id).cloned() else {
        return Lookup::NotGranted;
    };
    // The pair, not only its wire name: `a`/`_b` and `a_`/`b` share `mcp__a___b`, and the
    // service may still admit a pair the owner has since replaced by the other.
    if !roster
        .definition(&persona)
        .is_some_and(|definition| definition.grants_mcp(server, name))
    {
        return Lookup::NotGranted;
    }
    let Some(admitted) = core
        .services
        .get(&persona)
        .and_then(|service| service.admitted_mcp_tool(server, name))
    else {
        return Lookup::NotAdmitted(persona);
    };
    let wire_granted = core
        .grants
        .granted(&persona)
        .is_ok_and(|names| names.contains(&admitted.wire))
        || core
            .grants
            .whole_servers(&persona)
            .is_ok_and(|servers| servers.contains(server));
    if wire_granted {
        Lookup::Granted(persona, admitted)
    } else {
        Lookup::NotGranted
    }
}

/// What the engine records of a refusal, with its kind: withheld (a grant, a rule, the
/// ceiling), unreachable (the server, the rules), or a request the host does not send.
fn failure(refusal: &UnattendedRefusal) -> ToolFailure {
    let reason = reason(refusal);
    match refusal {
        UnattendedRefusal::NotAdmitted
        | UnattendedRefusal::Unavailable
        | UnattendedRefusal::RulesUnavailable => ToolFailure::Unavailable(reason),
        UnattendedRefusal::InvalidArguments(_) => ToolFailure::Invalid(reason),
        UnattendedRefusal::OutsideCeiling
        | UnattendedRefusal::Gated(_)
        | UnattendedRefusal::Denied(_)
        | UnattendedRefusal::NotAllowed(_) => ToolFailure::Refused(reason),
    }
}

/// Why nothing was sent, without server text.
fn reason(refusal: &UnattendedRefusal) -> String {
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
            let unavailable =
                |reason: &str| EffectOutcome::Failed(ToolFailure::Unavailable(reason.into()));
            let Some(core) = self.core.upgrade() else {
                return unavailable("the assistant's personas are stopped");
            };
            let mut found = lookup(&core, &request.persona, &request.server, &request.name);
            // A server still starting (just after the host started) is waited for, within the
            // call's own time, before the tool is taken as unreachable.
            if let Lookup::NotAdmitted(persona) = &found
                && let Some(service) = core.services.get(persona)
            {
                let _ = tokio::time::timeout(request.timeout, service.wait_for_mcp()).await;
                found = lookup(&core, &request.persona, &request.server, &request.name);
            }
            let (persona, admitted) = match found {
                Lookup::Granted(persona, admitted) => (persona, admitted),
                Lookup::NotGranted => {
                    return EffectOutcome::Failed(ToolFailure::Refused(
                        "the persona is not granted this exact tool now".into(),
                    ));
                }
                Lookup::NotAdmitted(_) => {
                    return unavailable("the persona's MCP server does not offer this tool now");
                }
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
                Ok(DirectOutcome::NotSent) => unavailable("the MCP server is not connected"),
                Ok(DirectOutcome::Unknown(_)) => EffectOutcome::InDoubt,
                Err(refusal) => EffectOutcome::Failed(failure(&refusal)),
            }
        })
    }
}

impl PersonaTools for HostTools {
    fn describe(&self, persona: &str, server: &str, name: &str) -> Option<ToolDescription> {
        let core = self.core.upgrade()?;
        match lookup(&core, persona, server, name) {
            Lookup::Granted(_, admitted) => Some(ToolDescription {
                input_schema: Some(admitted.input_schema),
            }),
            Lookup::NotGranted | Lookup::NotAdmitted(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::personas::{McpGrant, Persona, Roster};

    // Given a Shopper definition granting `a_`/`b`, which the owner's editor accepts in place of
    //   `a`/`_b` (both are valid grants and both are the wire name `mcp__a___b`)
    // When a call names each pair, and then the server `a` is granted whole
    // Then only the granted pair is granted, never the other one through the shared wire name;
    //   a whole server still grants every tool of it
    #[test]
    fn a_grant_is_matched_on_its_pair_never_on_its_wire_name_alone() {
        let mut definition = Roster::builtin()
            .definition(Persona::Shopper)
            .unwrap()
            .clone();
        let old = McpGrant {
            server: "a".into(),
            tool: "_b".into(),
        };
        let new = McpGrant {
            server: "a_".into(),
            tool: "b".into(),
        };
        assert_eq!((old.invalid(), new.invalid()), (None, None));
        assert_eq!(old.wire(), new.wire());
        definition.mcp = vec![new];
        definition.mcp_servers = vec![];
        assert!(definition.grants_mcp("a_", "b"));
        assert!(!definition.grants_mcp("a", "_b"));
        definition.mcp_servers = vec!["a".into()];
        assert!(definition.grants_mcp("a", "_b"));
    }
}
