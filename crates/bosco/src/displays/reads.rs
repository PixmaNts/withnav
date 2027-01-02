//! What an answer may give a display, and what can be read again without the owner. Both take the
//! closed list of Bosco's own reads and the outside tools whose server declares them read-only;
//! anything else may act: a workflow that would run again, a message that would leave twice. A
//! written rule that asks or denies stops a read made again alone; nothing else needs a rule.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bosco_core::display::{Held, OWN_READS as OWN};
use bosco_engine::ports::tools::{ToolFailure, ToolRequest};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use withnav_harness::mcp::DirectOutcome;
use withnav_harness::session::{AdmittedMcpTool, Consent};

use super::{Answered, ReadCall, data_of, named};
use crate::off_conversation::GrantedMcpTool;
use crate::persona_host::{HostCore, PersonaHost};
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

/// The native reads a workflow may also make alone.
const NATIVE: [&str; 4] = ["read", "grep", "glob", "fetch"];
/// How long one read may take when nobody watches.
const TIMEOUT: Duration = Duration::from_secs(60);
/// Who a read made again is recorded for.
const REQUESTER: &str = "kept-display";

/// What the answer of `read` may give a display. A call that acts only repeats what the model sent
/// it: a figure taken from there would be the model's under Bosco's mark.
pub(crate) fn held(read: &Answered) -> Held<'_> {
    let tool = read.call.tool.as_str();
    let own = OWN.contains(&tool);
    if !own && !NATIVE.contains(&tool) && read.call.seal.is_none() {
        return Held::Unfit;
    }
    match &read.data {
        Some(data) if own => Held::Own(data),
        Some(data) => Held::Outside(data),
        None => Held::Text,
    }
}

/// The fingerprint of each outside tool of `tools` that its server declares read-only now.
pub(crate) fn seals<'a>(
    core: &HostCore,
    persona: &Persona,
    tools: impl Iterator<Item = &'a str>,
) -> BTreeMap<String, String> {
    tools
        .filter_map(|tool| {
            let (.., admitted) = admitted(core, persona, tool)?;
            admitted
                .read_only
                .then_some((tool.to_owned(), admitted.declaration))
        })
        .collect()
}

/// Whether the model may draw again without the owner: he may have withdrawn the tool, or
/// forbidden it, since the answer.
///
/// # Errors
/// Why not, in words for him.
pub(crate) async fn may_draw(
    core: &Arc<HostCore>,
    persona: &Persona,
    layout: &Value,
) -> Result<(), String> {
    let tool = super::tool::DISPLAY;
    if !granted(core, persona, tool) {
        return Err("Ce persona n’a plus le droit de composer un affichage.".into());
    }
    persona_tools::may_read_own(core, persona, tool, layout)
        .await
        .map_err(|failure| match failure {
            ToolFailure::Refused(_) | ToolFailure::NeedsRule(_) => {
                "Vos règles ne laissent plus ce persona composer un affichage sans vous.".into()
            }
            _ => "Bosco n’a pas pu lire vos règles.".into(),
        })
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
    if !OWN.contains(&tool) && !NATIVE.contains(&tool) && !tool.starts_with("mcp__") {
        return Err(format!(
            "{} n’est pas une lecture que Bosco sait refaire sans vous.",
            named(tool)
        ));
    }
    if OWN.contains(&tool) {
        if !granted(core, persona, tool) {
            return Err(format!(
                "Ce persona n’a plus le droit de lire {}.",
                named(tool)
            ));
        }
        return persona_tools::may_read_own(core, persona, tool, &call.args)
            .await
            .map_err(|failure| refused(tool, &failure));
    }
    if NATIVE.contains(&tool) {
        return persona_tools::may_call_native(core, &native(persona, call))
            .await
            .map_err(|failure| refused(tool, &failure));
    }
    let Some(seal) = &call.seal else {
        return Err(format!(
            "Le serveur de {} ne déclare pas que cet outil ne fait que lire : Bosco ne le relance pas sans vous.",
            named(tool)
        ));
    };
    let Some((server, name, now)) = admitted(core, persona, tool) else {
        return Err(format!(
            "{} n’est pas joignable : son serveur est arrêté, ou l’outil n’existe plus.",
            named(tool)
        ));
    };
    if !now.read_only || now.declaration != *seal {
        return Err(format!(
            "{} a changé depuis cette réponse : son serveur ou ce qu’il en déclare n’est plus le même. Posez de nouveau la question.",
            named(tool)
        ));
    }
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
    let (output, structured) = if tool == crate::scheduled_task_tools::SCHEDULED_TASKS_READ {
        (
            crate::scheduled_task_tools::read_again(&core.engine, call.args.clone())
                .ok_or_else(failed)?,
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
    let (server, name, AdmittedMcpTool { wire, .. }) =
        admitted(core, persona, tool).ok_or_else(silent)?;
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
        host.call_mcp_tool(
            persona,
            REQUESTER,
            granted,
            arguments,
            &cancel,
            Consent::Read,
        ),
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
    // The address is the one a conversation already read: reading it again needs no rule.
    let site = call.args["url"]
        .as_str()
        .and_then(|url| reqwest::Url::parse(url).ok())
        .map(|url| url.origin().ascii_serialization());
    ToolRequest {
        step: None,
        persona: persona.id().to_owned(),
        server: bosco_core::definitions::rights::NATIVE_SERVER.to_owned(),
        name: call.tool.clone(),
        arguments: call.args.as_object().cloned().unwrap_or_default(),
        only_reads: true,
        requester: REQUESTER.to_owned(),
        sites: site.into_iter().collect(),
        timeout: TIMEOUT,
    }
}

fn granted(core: &HostCore, persona: &Persona, tool: &str) -> bool {
    core.grants
        .granted(persona)
        .is_ok_and(|names| names.contains(tool))
}

/// The outside tool of the wire name `tool`, with its server and its name there, when a running
/// server offers it.
fn admitted(
    core: &HostCore,
    persona: &Persona,
    tool: &str,
) -> Option<(String, String, AdmittedMcpTool)> {
    let service = core.service(persona)?;
    let tools = service.mcp_admitted_tools();
    let (server, name, _) = tools.into_iter().find(|(_, _, wire)| wire == tool)?;
    let admitted = service.admitted_mcp_tool(&server, &name)?;
    Some((server, name, admitted))
}

fn refused(tool: &str, failure: &ToolFailure) -> String {
    match failure {
        ToolFailure::Unavailable(_) | ToolFailure::NoAnswer(_) => {
            format!("{} n’a pas répondu.", named(tool))
        }
        ToolFailure::Rejected(_) | ToolFailure::Invalid(_) | ToolFailure::Unfit(_) => {
            format!("{} a refusé la demande.", named(tool))
        }
        ToolFailure::Refused(_) | ToolFailure::NeedsRule(_) => format!(
            "Bosco ne peut pas relire {} sans vous : une de vos règles le demande ou le refuse, ou il vise un fichier secret ou une adresse de votre réseau.",
            named(tool)
        ),
    }
}
