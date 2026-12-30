//! One tool call made by an MCP App, relayed by the client that shows the app.
//!
//! The app is a page its MCP server wrote, so its calls obey the Captain's permission rules as an
//! agent's do: same rule names, workspace, agent and control level as an agent's call of that tool
//! in the session the app was opened from. Three things differ. The permission flow is not asked:
//! it judges a call against the Captain's request, and an app's call has none. What nothing else
//! settles goes to the client as a question, and comes back with the Captain's answer: the client
//! holds his credential, so its word is his, except against a written `deny`. A rule table that
//! cannot be read refuses the call instead of asking, because an approval must never hide a `deny`.

use serde_json::{Map, Value, json};
use withnav_client_api::protocol::{McpAppApproval, McpAppQuestion};

use super::alone::NoFlows;
use super::service::{Service, SessionHandle, SessionId};
use crate::agent::host::{GatePoint, GateQuery};
use crate::error::ServerError;
use crate::mcp::McpUiError;
use crate::permission::decide::{self, Control, Decision, Input, Verdict};
use crate::permission::decisions::{self, CallSnapshot, MCP_APP_TURN, Outcome};
use crate::permission::floor::FloorContext;
use crate::permission::store::PermissionStore;
use crate::provider::ToolCall;
use crate::tools::Tool;

/// A tool call an MCP App asks for. `tool` is its name on `server`, or in a session.
#[derive(Debug, Clone)]
pub struct McpAppCall<'a> {
    /// The session the app was opened from.
    pub session: SessionId,
    pub server: &'a str,
    pub tool: &'a str,
    pub arguments: Map<String, Value>,
    /// The Captain's answer, once the client asked him.
    pub approval: Option<McpAppApproval>,
}

/// The control level the session's agent runs at now.
fn control(handle: &SessionHandle) -> Control {
    let selected = handle.selected();
    let bypass = &handle.status.bypass;
    if selected.execution.is_some_and(|execution| execution.yolo) {
        Control::Yolo
    } else if bypass.lock().unwrap_or_else(|e| e.into_inner()).enabled {
        Control::Bypass
    } else {
        Control::Normal
    }
}

impl Service {
    /// Makes the call when the session's rules, or the Captain where they leave it to him, let it
    /// run; see the module documentation. Every decision is written to the permission history.
    /// [`McpUiError::ApprovalRequired`] decides nothing: the call comes back with an answer.
    pub async fn call_mcp_from_app(&self, call: McpAppCall<'_>) -> Result<Value, ServerError> {
        let tool = self.mcp.ui_tool(call.server, call.tool, &call.arguments)?;
        let handle = self.routable_handle(call.session).await?;
        // A rule on this name is about the tool the session holds, whatever became ready since.
        if handle.mcp_tools.name_held_by_another(&tool) {
            return Err(McpUiError::UnknownTool.into());
        }
        let agent = handle.status.selection.current().id.as_str().to_owned();
        let control = control(&handle);
        let session = call.session.to_string();
        let decided = ToolCall {
            id: format!("{MCP_APP_TURN}:{}", ulid::Ulid::generate()),
            name: tool.name().to_owned(),
            args: Value::Object(call.arguments.clone()),
            args_valid: true,
        };
        let gate = |point| {
            let host = self.host();
            if !host.permits(&decided.name) {
                return Err(McpUiError::PermissionDenied(
                    "this host does not permit the tool".into(),
                ));
            }
            let refusal = host.refusal(&GateQuery {
                session: &session,
                agent: Some(&agent),
                point,
                call_id: Some(&decided.id),
                tool: &decided.name,
                only_reads: tool.only_reads(),
                args: &decided.args,
                target: None,
            });
            refusal.map_or(Ok(()), |why| Err(McpUiError::PermissionDenied(why)))
        };
        gate(GatePoint::Admission)?;

        let cx = FloorContext {
            workspace: handle.workspace.clone(),
            config_dir: Some(self.config.config_dir.clone()),
            data_dir: Some(self.config.data_dir.clone()),
            home: directories::BaseDirs::new().map(|dirs| dirs.home_dir().to_path_buf()),
            ..FloorContext::default()
        };
        // Opened and read on the blocking pool: the database may wait on another connection's
        // write for its busy timeout.
        let (store, lookup) = {
            let (data_dir, decided, cx, agent) = (
                self.config.data_dir.clone(),
                decided.clone(),
                cx.clone(),
                agent.clone(),
            );
            tokio::task::spawn_blocking(move || {
                let store = PermissionStore::open(&data_dir);
                if let Err(error) = &store {
                    tracing::warn!(%error, "permission rules unavailable for an MCP App call");
                }
                let store = store.ok();
                let lookup = decide::lookup(&input(control, &decided, &cx, store.as_ref(), &agent));
                (store.map(std::sync::Arc::new), lookup)
            })
            .await
            .map_err(|_| McpUiError::RulesUnavailable)?
        };
        // Yolo reads no rule, so it needs none.
        if control != Control::Yolo && store.is_none() {
            return Err(McpUiError::RulesUnavailable.into());
        }
        let lookup = lookup.map_err(|error| {
            tracing::warn!(%error, "permission rules not read for an MCP App call");
            McpUiError::RulesUnavailable
        })?;
        let input = input(control, &decided, &cx, store.as_deref(), &agent);
        let decision = decide::decide_with(&input, Ok(lookup), &NoFlows).await;

        let refused = call.approval == Some(McpAppApproval::Refused);
        let closed = call.approval == Some(McpAppApproval::Closed);
        // Who settled the call and the Captain's answer when it was him, or why it is refused.
        let (settled, answer) = match &decision.verdict {
            Verdict::Deny { rule, message } => {
                // The app and the Captain who opened it read this: the rule is his own.
                let message = rule.as_ref().map_or_else(
                    || message.clone(),
                    |rule| format!("Denied by your rule {} {}", rule.action, rule.resource),
                );
                (Err(McpUiError::PermissionDenied(message)), None)
            }
            _ if closed => (Err(McpUiError::Refused), None),
            _ if refused => (Err(McpUiError::Refused), Some("reject")),
            Verdict::Run { approved_by } => (Ok(approved_by.as_str()), None),
            Verdict::AskCaptain { reason, .. } => match call.approval {
                Some(McpAppApproval::Once) => (Ok("captain"), Some("allow_once")),
                Some(McpAppApproval::WhileOpen) => (Ok("captain"), Some("allow_while_open")),
                Some(McpAppApproval::Refused | McpAppApproval::Closed) | None => {
                    return Err(McpUiError::ApprovalRequired(Box::new(McpAppQuestion {
                        server: tool.server_id().to_owned(),
                        tool: tool.original_name().to_owned(),
                        permission: decided.name.clone(),
                        why: reason.clone(),
                    }))
                    .into());
                }
            },
        };
        if let Some(store) = &store {
            let mut row = row(
                &session,
                &agent,
                &handle,
                &decided,
                &decision,
                settled.as_ref().ok().copied(),
                answer,
            );
            // A rule that denies still did: only an undecided call is cancelled.
            if closed && !matches!(decision.verdict, Verdict::Deny { .. }) {
                row.outcome = Outcome::Cancelled;
            }
            // Off the call's path, as for an agent's call: waiting here on another connection's
            // write would let a `deny` written meanwhile go unread.
            store.detach(move |store| {
                if let Err(error) = store.record(&row) {
                    tracing::warn!(%error, "permission decision not recorded");
                }
            });
        }
        settled?;
        gate(GatePoint::Dispatch)?;
        Ok(self
            .mcp
            .call_admitted_ui_tool(&tool, call.arguments)
            .await?)
    }
}

fn input<'a>(
    control: Control,
    call: &'a ToolCall,
    cx: &'a FloorContext,
    store: Option<&'a PermissionStore>,
    agent: &'a str,
) -> Input<'a> {
    Input {
        control,
        call,
        commands: &[],
        cx,
        store,
        agent,
        caller: None,
        repeats: 1,
        validated: false,
        bound: None,
    }
}

/// The history row of a settled call; `approved_by` is `None` for a refused one.
fn row(
    session: &str,
    agent: &str,
    handle: &SessionHandle,
    call: &ToolCall,
    decision: &Decision,
    approved_by: Option<&str>,
    answer: Option<&str>,
) -> decisions::Decision {
    decisions::Decision {
        id: 0,
        time: crate::bus::event::now_rfc3339(),
        session_id: session.to_owned(),
        turn_id: MCP_APP_TURN.into(),
        call_id: call.id.clone(),
        request_id: None,
        agent: agent.to_owned(),
        workspace: handle.workspace.clone(),
        tool: call.name.clone(),
        call_snapshot: CallSnapshot {
            arguments: call.args.to_string(),
            truncated: false,
        },
        command_matches: decision.trace.command_matches.clone(),
        rule_id: decision.trace.rule_id,
        effect: decision.trace.effect,
        // `NoFlows` stands in for the flows: what it answers is no verdict of theirs.
        flow_verdict: None,
        flow_trace: None,
        captain_answer: answer.map(|decision| json!({"decision": decision})),
        outcome: if approved_by.is_some() {
            Outcome::Allowed
        } else {
            Outcome::Denied
        },
        approved_by: approved_by.map(str::to_owned),
    }
}
