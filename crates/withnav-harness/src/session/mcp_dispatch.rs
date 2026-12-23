//! One call of an MCP tool, made for the host outside any conversation: no model, no session
//! and nobody to ask. The call passes the checks a session's call of the same tool passes, read
//! when it is made, and runs only on an explicit written `allow` rule; anything a session would
//! ask about is refused, never approved.
//!
//! In order, each before anything is sent: the exact tool among the ones this service's MCP
//! manager admits (server, original name and wire name all match, the wire name unambiguous);
//! the tool ceiling of the service's current composition; its host gate at admission; the
//! arguments' bounds; the permission decision under normal control with no permission flow; the
//! gate again at dispatch. The decision accepts only a run approved by a written `allow` rule:
//! a `deny` rule, an `ask` rule, no rule, an unreadable rule table or a protected target is a
//! refusal, with zero requests to the server. The call itself is the one a session sends
//! ([`crate::mcp::McpTool::call_direct`]); what it came to says what is known, never whether
//! the tool changed anything.

use std::path::Path;

use futures::future::BoxFuture;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::Service;
use crate::agent::host::{GatePoint, GateQuery, HostComposition};
use crate::mcp::DirectOutcome;
use crate::permission::decide::{
    self, ApprovedBy, Control, FlowAnswer, FlowQuery, Input, PermissionFlows, ProtectedCheck,
    Verdict,
};
use crate::permission::floor::FloorContext;
use crate::permission::rules::Effect;
use crate::permission::store::PermissionStore;
use crate::provider::ToolCall;

/// One MCP tool call for the host. `workspace` and `agent` are the ones the service's sessions
/// for this caller run with: the permission rules are read for them. `requester` names who asks
/// (a workflow run), as the gate's session.
#[derive(Debug, Clone)]
pub struct UnattendedCall<'a> {
    pub workspace: &'a Path,
    pub agent: &'a str,
    pub requester: &'a str,
    pub server: &'a str,
    /// The tool's name on its server.
    pub tool: &'a str,
    /// The tool's name in a session (`mcp__<server>__<tool>`), as granted.
    pub wire: &'a str,
    pub arguments: Map<String, Value>,
}

/// Why a call was not sent: in every case the server received no request for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnattendedRefusal {
    /// No ready server of this service admits exactly this tool under this wire name.
    NotAdmitted,
    /// The service's tool ceiling does not hold the tool.
    OutsideCeiling,
    /// The host gate refused it; its reason.
    Gated(String),
    /// The arguments exceed the bounds of an MCP call.
    InvalidArguments(&'static str),
    /// The permission rules could not be read.
    RulesUnavailable,
    /// A permission rule denies it; the decision's message.
    Denied(String),
    /// Nothing allows it without asking someone: no written `allow` rule covers it, or an `ask`
    /// rule or the floor asks; the decision's reason.
    NotAllowed(String),
    /// The server is not connected now.
    Unavailable,
}

/// What lets an unattended call run without a written rule.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// Nothing: only a written `allow` rule.
    Rules,
    /// A declared read-only tool the host was granted.
    Granted,
    /// The same, handed a file.
    GrantedFile,
}

/// The permission flows of a call made outside a turn: none answers, so only the rules decide
/// and whatever they do not allow goes to a question, which [`Service::call_mcp_unattended`]
/// refuses and [`Service::call_mcp_from_app`] sends to the client.
pub(super) struct NoFlows;

impl PermissionFlows for NoFlows {
    fn flow<'a>(&'a self, _query: &'a FlowQuery<'a>) -> BoxFuture<'a, FlowAnswer> {
        Box::pin(async { FlowAnswer::ApplyRule })
    }

    fn protected_check<'a>(&'a self, _query: &'a FlowQuery<'a>) -> BoxFuture<'a, ProtectedCheck> {
        Box::pin(async { ProtectedCheck::Unavailable })
    }
}

fn gate(
    host: &HostComposition,
    call: &UnattendedCall<'_>,
    args: &Value,
    point: GatePoint,
) -> Result<(), UnattendedRefusal> {
    let query = GateQuery {
        session: call.requester,
        agent: Some(call.agent),
        point,
        call_id: None,
        tool: call.wire,
        args,
        target: None,
    };
    match host.refusal(&query) {
        None => Ok(()),
        Some(reason) => Err(UnattendedRefusal::Gated(reason)),
    }
}

/// An MCP tool this service admits now, as a host names it for an unattended call.
#[derive(Debug, Clone, PartialEq)]
pub struct AdmittedMcpTool {
    /// Its name in a session (`mcp__<server>__<tool>`), what grants and rules name.
    pub wire: String,
    /// The input schema the server advertises, as a session's model is given it.
    pub input_schema: Value,
    /// Its server declares that it changes nothing (`readOnlyHint: true`): the server's word.
    pub read_only: bool,
    /// SHA-256 of its server (id, command, address) and of the declaration that server sent, to
    /// tell a changed tool from the same one.
    pub declaration: String,
}

impl Service {
    /// The one MCP tool named exactly `tool` on `server` that this service admits now, when
    /// its wire name is unambiguous; reading it sends nothing to the server.
    pub fn admitted_mcp_tool(&self, server: &str, tool: &str) -> Option<AdmittedMcpTool> {
        use crate::tools::Tool;
        let admitted = self.mcp.admitted_by_name(server, tool)?;
        // A registry tool's schema is `{description, parameters}`: the input schema is the
        // `parameters` the server advertised, normalized as a session's model is given it.
        let input_schema = admitted.schema().get("parameters")?.clone();
        Some(AdmittedMcpTool {
            wire: admitted.name().to_owned(),
            input_schema,
            read_only: admitted.declared.read_only,
            declaration: admitted.declared.digest.clone(),
        })
    }

    /// Calls the MCP tool `call` names once, outside any conversation, if every check a
    /// session's call passes allows it now and a written `allow` rule approves it; see the
    /// module documentation. `Err` means nothing was sent. `cancel` interrupts the call.
    pub async fn call_mcp_unattended(
        &self,
        call: UnattendedCall<'_>,
        cancel: &CancellationToken,
    ) -> Result<DirectOutcome, UnattendedRefusal> {
        self.call_mcp_with_rules(call, cancel, Reading::Rules).await
    }

    /// Calls a declared read-only tool granted by the host, without prompting.
    pub async fn call_mcp_granted_read(
        &self,
        call: UnattendedCall<'_>,
        cancel: &CancellationToken,
    ) -> Result<DirectOutcome, UnattendedRefusal> {
        self.call_mcp_with_rules(call, cancel, Reading::Granted)
            .await
    }

    /// [`Service::call_mcp_granted_read`] with a file of the host's user among the arguments, so
    /// with that call's larger bound.
    pub async fn call_mcp_granted_file(
        &self,
        call: UnattendedCall<'_>,
        cancel: &CancellationToken,
    ) -> Result<DirectOutcome, UnattendedRefusal> {
        self.call_mcp_with_rules(call, cancel, Reading::GrantedFile)
            .await
    }

    async fn call_mcp_with_rules(
        &self,
        call: UnattendedCall<'_>,
        cancel: &CancellationToken,
        reading: Reading,
    ) -> Result<DirectOutcome, UnattendedRefusal> {
        let granted_read = reading != Reading::Rules;
        let tool = self
            .mcp
            .admitted_call(call.server, call.tool, call.wire)
            .ok_or(UnattendedRefusal::NotAdmitted)?;
        if granted_read && !tool.declared().0 {
            return Err(UnattendedRefusal::NotAdmitted);
        }
        let host = self.host();
        if !host.permits(call.wire) {
            return Err(UnattendedRefusal::OutsideCeiling);
        }
        let args = Value::Object(call.arguments.clone());
        gate(&host, &call, &args, GatePoint::Admission)?;
        let check = if reading == Reading::GrantedFile {
            crate::mcp::check_file_arguments
        } else {
            crate::mcp::check_arguments
        };
        check(&call.arguments).map_err(UnattendedRefusal::InvalidArguments)?;
        let decided = ToolCall {
            id: format!("unattended:{}", call.requester),
            name: call.wire.to_owned(),
            args: args.clone(),
            args_valid: true,
        };
        let cx = FloorContext {
            workspace: call.workspace.to_path_buf(),
            config_dir: Some(self.config.config_dir.clone()),
            data_dir: Some(self.config.data_dir.clone()),
            home: directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()),
            ..FloorContext::default()
        };
        // The rule table is opened and read on the blocking pool, as a session reads it: the
        // database may wait on another connection's write for its busy timeout.
        let (store, lookup) = {
            let (data_dir, decided, cx, agent) = (
                self.config.data_dir.clone(),
                decided.clone(),
                cx.clone(),
                call.agent.to_owned(),
            );
            tokio::task::spawn_blocking(move || {
                let store = PermissionStore::open(&data_dir).ok()?;
                let lookup = decide::lookup(&Input {
                    control: Control::Normal,
                    call: &decided,
                    commands: &[],
                    cx: &cx,
                    store: Some(&store),
                    agent: &agent,
                    repeats: 1,
                    validated: false,
                    bound: None,
                });
                Some((store, lookup))
            })
            .await
            .ok()
            .flatten()
            .ok_or(UnattendedRefusal::RulesUnavailable)?
        };
        let lookup = lookup.map_err(|_| UnattendedRefusal::RulesUnavailable)?;
        let input = Input {
            control: Control::Normal,
            call: &decided,
            commands: &[],
            cx: &cx,
            store: Some(&store),
            agent: call.agent,
            repeats: 1,
            validated: false,
            bound: None,
        };
        let decision = decide::decide_with(&input, Ok(lookup), &NoFlows).await;
        match decision.verdict {
            Verdict::Run {
                approved_by: ApprovedBy::Rule,
            } if decision.trace.rule_id.is_some()
                && decision.trace.effect == Some(Effect::Allow)
                && !decision.trace.unconstrained => {}
            Verdict::Deny { message, .. } => return Err(UnattendedRefusal::Denied(message)),
            Verdict::AskCaptain { reason, .. } => {
                if !granted_read
                    || decision.trace.rule_id.is_some()
                    || decision.trace.effect.is_some()
                    || decision.trace.floor.is_some()
                {
                    return Err(UnattendedRefusal::NotAllowed(reason));
                }
            }
            Verdict::Run { approved_by } => {
                return Err(UnattendedRefusal::NotAllowed(format!(
                    "approved by {} and not by a written allow rule",
                    approved_by.as_str()
                )));
            }
        }
        // Read again right before the request: a grant revoked during the decision stops it.
        let host = self.host();
        if !host.permits(call.wire) {
            return Err(UnattendedRefusal::OutsideCeiling);
        }
        gate(&host, &call, &args, GatePoint::Dispatch)?;
        match tool.call_direct(call.arguments, cancel).await {
            DirectOutcome::NotSent => Err(UnattendedRefusal::Unavailable),
            outcome => Ok(outcome),
        }
    }
}
