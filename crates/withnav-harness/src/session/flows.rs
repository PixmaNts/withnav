//! Root-only flow event adapters. Effects bypass command admission entirely.
use crate::flows::runtime::{ContextSnapshot, FlowEffects, FlowRuntime};
use instinct_flow::{ApplyError, BoxFuture, Event, InputValue, ProposedAction};
use serde_json::json;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

pub(crate) struct Effects {
    pub runtime: std::sync::Weak<FlowRuntime>,
    pub status: Arc<crate::bus::runtime::RuntimeStatus>,
    pub sequencer: crate::bus::sequencer::Sequencer,
    pub turn_end: bool,
}
impl FlowEffects for Effects {
    fn effect<'a>(
        &'a self,
        flow: &'a str,
        run_id: &'a str,
        action: &'a ProposedAction,
        cancel: &'a CancellationToken,
    ) -> BoxFuture<'a, Result<(), ApplyError>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(ApplyError("session stopped".into()));
            }
            let text = match action.action.as_str() {
                "wake" => action.params.get("note"),
                "inject_note" => action.params.get("text"),
                // Remark delivery belongs to the replaceable editor sink.
                "remark" => {
                    return match self.runtime.upgrade() {
                        Some(runtime) => {
                            runtime.effects().effect(flow, run_id, action, cancel).await
                        }
                        None => Err(ApplyError("workspace stopped".into())),
                    };
                }
                "log" => return Ok(()),
                _ => return Err(ApplyError("unknown flow effect".into())),
            }
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| ApplyError("missing flow text".into()))?;
            self.status
                .queue_flow_note_report(
                    text.to_string(),
                    flow.to_string(),
                    run_id.to_string(),
                    action.action == "wake",
                    self.turn_end,
                )
                .map_err(ApplyError)
        })
    }
    fn audience(&self) -> Option<ulid::Ulid> {
        self.notices().audience()
    }
    fn instinct_unavailable(&self, message: &str) {
        self.notices().instinct_unavailable(message);
    }
    fn instinct_rejected(&self, status: u16, reason: Option<&str>) {
        self.notices().instinct_rejected(status, reason);
    }
}
impl Effects {
    fn notices(&self) -> Notices<'_> {
        Notices(&self.sequencer)
    }
}

/// The effects of a subagent's flows: none, but for what they say about Instinct, which goes to
/// the parent's conversation since nobody reads the subagent's own.
pub(crate) struct ChildEffects {
    pub parent: crate::bus::sequencer::Sequencer,
}
impl FlowEffects for ChildEffects {
    fn effect<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: &'a ProposedAction,
        _: &'a CancellationToken,
    ) -> BoxFuture<'a, Result<(), ApplyError>> {
        Box::pin(async { Ok(()) })
    }
    fn audience(&self) -> Option<ulid::Ulid> {
        Notices(&self.parent).audience()
    }
    fn instinct_unavailable(&self, message: &str) {
        Notices(&self.parent).instinct_unavailable(message);
    }
    fn instinct_rejected(&self, status: u16, reason: Option<&str>) {
        Notices(&self.parent).instinct_rejected(status, reason);
    }
}

/// What the clients of one conversation are told about Instinct.
struct Notices<'a>(&'a crate::bus::sequencer::Sequencer);
impl Notices<'_> {
    /// Nobody once the conversation is closed: it can be opened again.
    fn audience(&self) -> Option<ulid::Ulid> {
        (!self.0.is_closed()).then(|| self.0.session_id())
    }
    fn instinct_unavailable(&self, message: &str) {
        self.publish(message, json!({"warning":"instinct unavailable"}));
    }
    fn instinct_rejected(&self, status: u16, reason: Option<&str>) {
        let why = reason.map(|r| format!(": {r}")).unwrap_or_default();
        self.publish(
            &format!("Instinct refused the request (HTTP {status}){why}"),
            json!({"warning":"instinct rejected","status":status,"reason":reason}),
        );
    }
    /// Tell the Captain's clients about Instinct through a failed
    /// `command.result` named `flow_notice`, the one shape they render for it.
    /// Clients show `error` as the text of a failed result.
    fn publish(&self, error: &str, data: serde_json::Value) {
        let _ = self.0.publish(crate::bus::sequencer::Candidate::new(
            crate::bus::event::EventKind::CommandResult,
            json!({"operation_id":ulid::Ulid::generate(),"name":"flow_notice","ok":false,"error":error,"data":data}),
        ));
    }
}

pub(crate) fn context(handle: &super::service::SessionHandle, session_id: &str) -> ContextSnapshot {
    let selected = handle.selected();
    let mut context = ContextSnapshot {
        workspace: Some(handle.workspace.clone()),
        ..Default::default()
    };
    for (name, value) in [
        ("session.id", json!(session_id)),
        ("session.agent", json!(selected.agent)),
        ("session.model", json!(selected.alias)),
        ("session.workspace", json!(handle.workspace)),
    ] {
        context.values.insert(
            name.into(),
            InputValue {
                value: Some(value),
                cut: false,
                redacted: false,
            },
        );
    }
    context
}

pub(crate) async fn received(
    handle: &super::service::SessionHandle,
    command: &crate::bus::command::Command,
) {
    if command.from_captain() {
        handle.status.flow_captain_message();
    }
    let Some(runtime) = &handle.flows else {
        return;
    };
    let author = if command.from_captain() {
        "captain"
    } else if command.source_actor_id.starts_with("agent:") {
        "subagent"
    } else {
        "system"
    };
    let text = command.text_content();
    // An MCP prompt's messages travel in the Captain's message but are the server's text.
    let text = if command.from_captain() {
        crate::mcp::captain_prose(&text)
    } else {
        &text
    };
    let mut payload =
        json!({"command_id":command.command_id.to_string(),"author":author,"text":text});
    if let Some(name) = command.content.iter().find_map(|block| match block {
        crate::bus::command::ContentBlock::LoadedSkill { name, .. } => Some(name),
        _ => None,
    }) {
        payload["selected_skill"] = json!({"name":name,"origin":"captain"});
    }
    runtime
        .evaluate_with_effects(
            Event {
                trigger: "message.received".into(),
                payload,
            },
            context(handle, &command.session_id.to_string()),
            handle.session_cancel.clone(),
            Arc::new(Effects {
                runtime: Arc::downgrade(runtime),
                status: handle.status.clone(),
                sequencer: handle.sequencer.clone(),
                turn_end: false,
            }),
        )
        .await;
}

pub(crate) fn hook(
    runtime: &Arc<FlowRuntime>,
    session_id: String,
    selected: Arc<std::sync::Mutex<super::service::SelectedModel>>,
    status: Arc<crate::bus::runtime::RuntimeStatus>,
    sequencer: crate::bus::sequencer::Sequencer,
) -> Arc<dyn crate::agent::flow_hook::ToolCallFlows> {
    runtime.tool_hook_with_effects(
        session_id,
        selected,
        Arc::new(Effects {
            runtime: Arc::downgrade(runtime),
            status,
            sequencer,
            turn_end: false,
        }),
    )
}

pub(crate) async fn settled(handle: super::service::SessionHandle, session_id: String) {
    let Some(runtime) = handle.flows.clone() else {
        return;
    };
    let Ok(subscription) = handle.sequencer.subscribe_live().await else {
        return;
    };
    tokio::spawn(async move {
        let mut receiver = subscription.receiver;
        let mut texts = std::collections::BTreeMap::new();
        loop {
            let event = tokio::select! { biased;
                _ = handle.session_cancel.cancelled() => break,
                event = receiver.recv() => match event { Some(event) => event, None => break },
            };
            let Some(turn_id) = event.payload["turn_id"].as_str() else {
                continue;
            };
            if event.kind == "llm.response"
                && let Some(text) = event.payload["message"]["text"].as_str()
            {
                texts.insert(turn_id.to_string(), text.to_string());
            }
            if event.kind != "turn.end" {
                continue;
            }
            let status = match event.payload["outcome"].as_str() {
                Some("done") => "completed",
                Some("interrupted") => "interrupted",
                Some("error") => "failed",
                _ => {
                    texts.remove(turn_id);
                    continue;
                }
            };
            let payload = json!({"turn_id":turn_id,"text":texts.remove(turn_id).unwrap_or_default(),"status":status});
            let runtime = runtime.clone();
            let context = context(&handle, &session_id);
            let cancel = handle.session_cancel.clone();
            let effects = Arc::new(Effects {
                runtime: Arc::downgrade(&runtime),
                status: handle.status.clone(),
                sequencer: handle.sequencer.clone(),
                turn_end: true,
            });
            tokio::spawn(async move {
                runtime
                    .evaluate_with_effects(
                        Event {
                            trigger: "turn.end".into(),
                            payload,
                        },
                        context,
                        cancel,
                        effects,
                    )
                    .await;
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The `command.result` payload a notice of `raise` publishes.
    async fn notice(raise: impl FnOnce(&Effects)) -> serde_json::Value {
        let sequencer = crate::bus::sequencer::Sequencer::spawn(
            ulid::Ulid::generate(),
            crate::bus::SessionBus::default(),
            0,
        );
        let mut live = sequencer.subscribe_live().await.unwrap().receiver;
        raise(&Effects {
            runtime: std::sync::Weak::new(),
            status: Arc::new(crate::bus::runtime::RuntimeStatus::default()),
            sequencer: sequencer.clone(),
            turn_end: false,
        });
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), live.recv())
            .await
            .expect("a notice is published")
            .expect("the session is open");
        assert_eq!(event.kind, "command.result");
        event.payload
    }

    // A refused Instinct request (HTTP 4xx) raised nothing for three days
    // (2026-11-23..25). The Captain's clients must receive the status and the
    // provider's reason, in the notice shape they already render.
    #[tokio::test]
    async fn a_refused_instinct_request_tells_the_captain_the_status_and_the_reason() {
        let payload =
            notice(|effects| effects.instinct_rejected(400, Some("model x has no systemone API")))
                .await;
        assert_eq!(payload["name"], "flow_notice");
        assert_eq!(payload["ok"], false);
        assert_eq!(
            payload["error"],
            "Instinct refused the request (HTTP 400): model x has no systemone API"
        );
        assert!(payload["operation_id"].is_string());
        assert_eq!(
            payload["data"],
            json!({
                "warning": "instinct rejected",
                "status": 400,
                "reason": "model x has no systemone API",
            })
        );
        // A provider that gave no reason (or echoed a credential) leaves it null.
        let payload = notice(|effects| effects.instinct_rejected(401, None)).await;
        assert_eq!(
            payload["data"],
            json!({"warning": "instinct rejected", "status": 401, "reason": null})
        );
    }

    #[tokio::test]
    async fn the_outage_notice_keeps_its_payload() {
        let payload = notice(|effects| {
            effects.instinct_unavailable("Instinct did not answer: provider unreachable")
        })
        .await;
        assert_eq!(
            payload["error"],
            "Instinct did not answer: provider unreachable"
        );
        assert_eq!(payload["name"], "flow_notice");
        assert_eq!(payload["ok"], false);
        assert_eq!(payload["data"], json!({"warning": "instinct unavailable"}));
    }
}
