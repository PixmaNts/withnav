//! Calls made outside any conversation: a workflow's step, an app in service, a display made
//! again. Nobody is there to be asked, so what the permission decision would ask is refused.
//!
//! [`Consent`] says what the caller's frame already holds. [`Service::may_call_alone`] decides and
//! sends nothing; [`Service::call_alone`] sends one MCP call after the checks a session's call of
//! the same tool passes: the exact tool admitted (server, original name and wire name), the tool
//! ceiling, the host gate, the arguments' bounds, the decision, then ceiling and gate again.

use std::path::Path;

use futures::future::BoxFuture;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use super::Service;
use crate::agent::host::{GatePoint, GateQuery};
use crate::mcp::DirectOutcome;
use crate::permission::decide::{
    self, Control, FlowAnswer, FlowQuery, Input, PermissionFlows, ProtectedCheck, Verdict,
};
use crate::permission::floor::FloorContext;
use crate::permission::rules::Rule;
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

/// What the frame of a call made outside a conversation has already consented to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// Nothing: only a written `allow` rule lets the call run.
    Written,
    /// A list the owner accepted names the tool: a written rule may still ask or deny.
    Listed,
    /// As [`Consent::Listed`], for a read the host was granted: the tool's server must declare
    /// that it changes nothing.
    Read,
    /// [`Consent::Read`] with a file of the owner's among the arguments, so with that call's
    /// larger bound.
    File,
}

/// One call to decide, as a session of `agent` working in `workspace` would make it.
#[derive(Debug, Clone, Copy)]
pub struct AloneCall<'a> {
    pub workspace: &'a Path,
    pub agent: &'a str,
    pub requester: &'a str,
    /// The tool as rules name it: a native name, or an MCP wire name.
    pub tool: &'a str,
    pub args: &'a Value,
    /// The file it was bound to, for a native file tool.
    pub target: Option<&'a Path>,
}

/// Why the decision withholds a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withheld {
    pub refusal: UnattendedRefusal,
    /// Nothing but the lack of a written `allow` rule stops it.
    pub unruled: bool,
}

/// The permission flows of a call made outside a turn: none answers, so only the rules decide
/// and whatever they do not allow goes to a question, which [`Service::may_call_alone`]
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

    /// Whether the decision lets `call` run with nobody to ask; nothing is run or sent. The rule
    /// that lets it, or `None` when none was needed (a list, a read inside the folder). The
    /// caller has checked that the tool is held.
    pub async fn may_call_alone(
        &self,
        call: AloneCall<'_>,
        consent: Consent,
    ) -> Result<Option<Rule>, Withheld> {
        let unreadable = || Withheld {
            refusal: UnattendedRefusal::RulesUnavailable,
            unruled: false,
        };
        let control = match consent {
            Consent::Written => Control::Normal,
            Consent::Listed | Consent::Read | Consent::File => Control::Listed,
        };
        let decided = ToolCall {
            id: format!("unattended:{}", call.requester),
            name: call.tool.to_owned(),
            args: call.args.clone(),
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
        let (store, lookup, decided, cx) = {
            let (data_dir, agent) = (self.config.data_dir.clone(), call.agent.to_owned());
            let bound = call.target.map(Path::to_path_buf);
            tokio::task::spawn_blocking(move || {
                let store = PermissionStore::open(&data_dir).ok()?;
                let lookup = decide::lookup(&Input {
                    control,
                    call: &decided,
                    commands: &[],
                    cx: &cx,
                    store: Some(&store),
                    agent: &agent,
                    repeats: 1,
                    validated: false,
                    bound: bound.as_deref(),
                })
                .ok()?;
                Some((store, lookup, decided, cx))
            })
            .await
            .ok()
            .flatten()
            .ok_or_else(unreadable)?
        };
        let rule = lookup.rule().cloned();
        let input = Input {
            control,
            call: &decided,
            commands: &[],
            cx: &cx,
            store: Some(&store),
            agent: call.agent,
            repeats: 1,
            validated: false,
            bound: call.target,
        };
        let decision = decide::decide_with(&input, Ok(lookup), &NoFlows).await;
        match decision.verdict {
            Verdict::Run { .. } => Ok(rule),
            Verdict::Deny { message, .. } => Err(Withheld {
                refusal: UnattendedRefusal::Denied(message),
                unruled: false,
            }),
            Verdict::AskCaptain { reason, .. } => Err(Withheld {
                unruled: rule.is_none() && decision.trace.floor.is_none(),
                refusal: UnattendedRefusal::NotAllowed(reason),
            }),
        }
    }

    /// Calls the MCP tool `call` names once, outside any conversation, if every check allows it
    /// now; see the module documentation. `Err` means nothing was sent. `cancel` interrupts it.
    pub async fn call_alone(
        &self,
        call: UnattendedCall<'_>,
        consent: Consent,
        cancel: &CancellationToken,
    ) -> Result<DirectOutcome, UnattendedRefusal> {
        let tool = self
            .mcp
            .admitted_call(call.server, call.tool, call.wire)
            .ok_or(UnattendedRefusal::NotAdmitted)?;
        if matches!(consent, Consent::Read | Consent::File) && !tool.declared().0 {
            return Err(UnattendedRefusal::NotAdmitted);
        }
        let args = Value::Object(call.arguments.clone());
        let held = |point| {
            let host = self.host();
            if !host.permits(call.wire) {
                return Err(UnattendedRefusal::OutsideCeiling);
            }
            let refusal = host.refusal(&GateQuery {
                session: call.requester,
                agent: Some(call.agent),
                point,
                call_id: None,
                tool: call.wire,
                args: &args,
                target: None,
            });
            refusal.map_or(Ok(()), |why| Err(UnattendedRefusal::Gated(why)))
        };
        held(GatePoint::Admission)?;
        let check = if consent == Consent::File {
            crate::mcp::check_file_arguments
        } else {
            crate::mcp::check_arguments
        };
        check(&call.arguments).map_err(UnattendedRefusal::InvalidArguments)?;
        let decided = AloneCall {
            workspace: call.workspace,
            agent: call.agent,
            requester: call.requester,
            tool: call.wire,
            args: &args,
            target: None,
        };
        self.may_call_alone(decided, consent)
            .await
            .map_err(|withheld| withheld.refusal)?;
        // Read again right before the request: a grant revoked during the decision stops it.
        held(GatePoint::Dispatch)?;
        match tool.call_direct(call.arguments, cancel).await {
            DirectOutcome::NotSent => Err(UnattendedRefusal::Unavailable),
            outcome => Ok(outcome),
        }
    }
}
