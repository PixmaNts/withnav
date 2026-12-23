//! What can be read again without the owner: Bosco's own engine, his files and the web as his
//! written rules already allow them, and the outside tools he always allows. Everything else he
//! allowed for one call, or it acts: a workflow that would run again, a message that would leave
//! twice.

use std::sync::Arc;
use std::time::Duration;

use assistant_engine::ports::tools::{ToolFailure, ToolRequest};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use withnav_harness::mcp::DirectOutcome;

use super::{Answered, ReadCall, data_of, named};
use crate::persona_host::{GrantedMcpTool, HostCore, PersonaHost};
use crate::persona_tools;
use crate::personas::Persona;

/// Calls that only serve the conversation: they are no reading, and nothing is lost without them.
pub(crate) const HOUSEKEEPING: [&str; 5] = [
    "skill",
    "ask",
    "workflow_search",
    super::tool::DISPLAY,
    super::tool::DISPLAY_KEEP,
];

/// The reads of Bosco's own engine.
const OWN: [&str; 6] = [
    "tasks_read",
    "workflows_read",
    "runs_read",
    "cards_read",
    "timers_read",
    crate::mission_tools::MISSIONS_READ,
];
/// The native reads a workflow may also make alone.
const NATIVE: [&str; 4] = ["read", "grep", "glob", "fetch"];
/// How long one read may take when nobody watches.
const TIMEOUT: Duration = Duration::from_secs(60);
/// Who a read made again is recorded for.
const REQUESTER: &str = "kept-display";

/// Whether Bosco knows by itself that `tool` changes nothing.
pub(crate) fn only_reads(tool: &str) -> bool {
    OWN.contains(&tool) || NATIVE.contains(&tool)
}

/// Whether `call` could be made again now without the owner; nothing is called.
///
/// # Errors
/// Why not, in words for him.
pub(crate) async fn again(
    core: &Arc<HostCore>,
    persona: &Persona,
    call: &ReadCall,
) -> Result<(), String> {
    let tool = call.tool.as_str();
    if !only_reads(tool) && !tool.starts_with("mcp__") {
        return Err(format!(
            "{} n’est pas une lecture que Bosco sait refaire sans vous.",
            named(tool)
        ));
    }
    if OWN.contains(&tool) {
        return if granted(core, persona, tool) {
            Ok(())
        } else {
            Err(withdrawn(tool))
        };
    }
    if NATIVE.contains(&tool) {
        return persona_tools::may_call_native(core, &native(persona, call))
            .await
            .map_err(|failure| refused(tool, &failure));
    }
    let Some((server, name, _)) = admitted(core, persona, tool) else {
        return Err(format!(
            "{} n’est pas joignable : son serveur est arrêté, ou l’outil n’existe plus.",
            named(tool)
        ));
    };
    persona_tools::may_call_mcp(core, persona, &server, &name, tool, &call.args)
        .await
        .map_err(|failure| refused(tool, &failure))
}

/// Makes `call` again, under every check a call nobody watches has.
///
/// # Errors
/// Why there is no answer, in words for the owner.
pub(crate) async fn read(
    core: &Arc<HostCore>,
    persona: &Persona,
    call: &ReadCall,
) -> Result<Answered, String> {
    let tool = call.tool.as_str();
    again(core, persona, call).await?;
    let failed = || format!("{} a répondu par une erreur.", named(tool));
    let (output, structured) = if tool == crate::mission_tools::MISSIONS_READ {
        (
            crate::mission_tools::read_again(&core.engine, call.args.clone()).ok_or_else(failed)?,
            None,
        )
    } else if OWN.contains(&tool) {
        (
            crate::engine_tools::read_again(&core.engine, persona, tool, call.args.clone())
                .await
                .ok_or_else(failed)?,
            None,
        )
    } else if NATIVE.contains(&tool) {
        let answer = persona_tools::call_native(core, &native(persona, call))
            .await
            .map_err(|failure| refused(tool, &failure))?;
        (
            answer
                .text
                .filter(|_| !answer.is_error)
                .ok_or_else(failed)?,
            None,
        )
    } else {
        outside(core, persona, call).await?
    };
    Ok(Answered {
        call: call.clone(),
        data: data_of(&output, structured.as_ref()),
        output,
    })
}

async fn outside(
    core: &Arc<HostCore>,
    persona: &Persona,
    call: &ReadCall,
) -> Result<(String, Option<Value>), String> {
    let tool = call.tool.as_str();
    let silent = || format!("{} n’a pas répondu.", named(tool));
    let (server, name, wire) = admitted(core, persona, tool).ok_or_else(silent)?;
    let arguments = call.args.as_object().cloned().unwrap_or_default();
    let host = PersonaHost::from_core(Arc::clone(core));
    let cancel = CancellationToken::new();
    let _stop = cancel.clone().drop_guard();
    let granted = GrantedMcpTool {
        server: &server,
        tool: &name,
        wire: &wire,
    };
    let answer = tokio::time::timeout(
        TIMEOUT,
        host.call_mcp_tool(persona, REQUESTER, granted, arguments, &cancel),
    )
    .await;
    match answer {
        Ok(Ok(DirectOutcome::Answered {
            structured,
            text,
            is_error: false,
            ..
        })) => {
            // A text cut short is not the data it was.
            let text = text
                .filter(|text| !text.cut)
                .map(|text| text.text)
                .unwrap_or_default();
            Ok((text, structured))
        }
        Ok(Ok(DirectOutcome::Answered { .. } | DirectOutcome::Rejected(_))) => {
            Err(format!("{} a répondu par une erreur.", named(tool)))
        }
        Ok(Err(refusal)) => Err(refused(tool, &persona_tools::failure(&refusal))),
        Ok(Ok(DirectOutcome::NotSent | DirectOutcome::Unknown(_))) | Err(_) => Err(silent()),
    }
}

fn native(persona: &Persona, call: &ReadCall) -> ToolRequest {
    ToolRequest {
        persona: persona.id().to_owned(),
        server: assistant_core::definitions::rights::NATIVE_SERVER.to_owned(),
        name: call.tool.clone(),
        arguments: call.args.as_object().cloned().unwrap_or_default(),
        requester: REQUESTER.to_owned(),
        timeout: TIMEOUT,
    }
}

fn granted(core: &HostCore, persona: &Persona, tool: &str) -> bool {
    core.grants
        .granted(persona)
        .is_ok_and(|names| names.contains(tool))
}

/// The server, name and wire name behind the wire name `tool`, when a running server offers it.
fn admitted(core: &HostCore, persona: &Persona, tool: &str) -> Option<(String, String, String)> {
    let tools = core.services.get(persona)?.mcp_admitted_tools();
    tools.into_iter().find(|(_, _, wire)| wire == tool)
}

fn withdrawn(tool: &str) -> String {
    format!("Ce persona n’a plus le droit de lire {}.", named(tool))
}

fn refused(tool: &str, failure: &ToolFailure) -> String {
    match failure {
        ToolFailure::Unavailable(_) | ToolFailure::NoAnswer(_) => {
            format!("{} n’a pas répondu.", named(tool))
        }
        ToolFailure::Rejected(_) | ToolFailure::Invalid(_) => {
            format!("{} a refusé la demande.", named(tool))
        }
        ToolFailure::Refused(_) | ToolFailure::NeedsRule(_) => format!(
            "{} demande votre accord à chaque fois : autorisez-le « toujours » pour que Bosco puisse le relire seul.",
            named(tool)
        ),
    }
}
