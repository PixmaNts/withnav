//! What the session's events become.

use serde_json::{Value, json};
use withnav_client::client::PermissionBinding;
use withnav_client_api::command::is_captain_source;
use withnav_client_api::event::EventEnvelope;

use super::{Question, Session};
use crate::app::acp::translate::{self, chunk};

impl Session {
    pub(super) fn event(&mut self, event: EventEnvelope) {
        if self.last_seq.is_some_and(|seq| event.seq <= seq) {
            return;
        }
        self.last_seq = Some(event.seq);
        if !matches!(
            event.kind.as_str(),
            "llm.delta" | "context.updated" | "context.compacting" | "mcp.status"
        ) {
            self.stored_seq = self.last_seq;
        }
        let p = &event.payload;
        let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
        match event.kind.as_str() {
            "message.received" => {
                let command = text(&p["command_id"]);
                if let Some(prompt) = &mut self.prompt {
                    prompt.received |= prompt.command_id == command;
                }
                // A question answered by a message, wherever it was written, is settled.
                if is_captain_source(&text(&p["source"])) {
                    self.drop_asks();
                    if !self.own.contains(&command) {
                        self.update(chunk("user_message_chunk", &text(&p["content"])));
                    }
                }
            }
            // Stopped in nav: what runs here is over.
            "session.end" if !self.replaying => self.finish("cancelled"),
            "turn.start" => {
                self.running = true;
                self.stop_reason = "end_turn";
                self.turn_error = None;
                if let Some(prompt) = &mut self.prompt {
                    prompt.started |= prompt.received;
                }
            }
            "llm.delta" => {
                let step = self.streamed.entry(text(&p["step_id"])).or_default();
                let delta = &p["delta"];
                let piece = text(&delta["text"]);
                match delta["delta_type"].as_str() {
                    Some("text") => {
                        step.0.push_str(&piece);
                        self.update(chunk("agent_message_chunk", &piece));
                    }
                    Some("thinking") => {
                        step.1.push_str(&piece);
                        self.update(chunk("agent_thought_chunk", &piece));
                    }
                    _ => {}
                }
            }
            "llm.response" => {
                // Only what the deltas did not already carry.
                let (answer, thought) = self
                    .streamed
                    .remove(&text(&p["step_id"]))
                    .unwrap_or_default();
                for (kind, full, sent) in [
                    (
                        "agent_thought_chunk",
                        text(&p["message"]["thinking"]),
                        thought,
                    ),
                    ("agent_message_chunk", text(&p["message"]["text"]), answer),
                ] {
                    let rest = full.strip_prefix(&sent).unwrap_or_default();
                    if !rest.is_empty() {
                        self.update(chunk(kind, rest));
                    }
                }
                if p["finish_reason"] == "length" {
                    self.stop_reason = "max_tokens";
                }
            }
            "tool.pre_call" => {
                let id = text(&p["tool_call_id"]);
                if self.calls.get(&id).is_some_and(|(_, shown)| *shown) {
                    self.update(json!({
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": id,
                        "status": "in_progress",
                    }));
                } else {
                    let call = translate::tool_call(
                        &id,
                        &text(&p["name"]),
                        &p["args"],
                        &self.workspace,
                        "in_progress",
                    );
                    self.update(call.clone());
                    self.calls.insert(id, (call, self.show));
                }
            }
            "tool.post_call" => {
                let id = text(&p["tool_call_id"]);
                self.settle(&id, &text(&p["status"]), &text(&p["output"]));
            }
            "context.updated" => {
                if let (Some(used), Some(size)) =
                    (p["estimate_total"].as_u64(), p["window"].as_u64())
                {
                    self.usage(used, size);
                }
            }
            "permission.requested" => {
                // A subagent's calls are numbered apart from this session's.
                let child = p["child_session_id"].as_str();
                let id = text(&p["tool_call_id"]);
                let id = match child {
                    Some(child) => format!("{child}/{id}"),
                    None => id,
                };
                let arguments = text(&p["arguments"]);
                // Cut to 4 KiB by the server, so it may not be JSON any more.
                let args = serde_json::from_str(&arguments)
                    .unwrap_or_else(|_| json!({"arguments": arguments}));
                let mut call =
                    translate::tool_call(&id, &text(&p["tool"]), &args, &self.workspace, "pending");
                let shown = self.calls.get(&id).is_some_and(|(_, shown)| *shown);
                if !shown {
                    self.update(call.clone());
                    self.calls.insert(id, (call.clone(), self.show));
                }
                if let Some(call) = call.as_object_mut() {
                    call.remove("sessionUpdate");
                }
                self.question(Question::Permission {
                    request_id: text(&p["request_id"]),
                    binding: p["call_digest"].as_str().zip(p["turn_id"].as_str()).map(
                        |(digest, turn)| PermissionBinding {
                            call_digest: digest.into(),
                            turn_id: turn.into(),
                        },
                    ),
                    always: p["always_label"].as_str().map(str::to_string),
                    child: child.is_some(),
                    call,
                });
            }
            "permission.resolved" => {
                let settled = text(&p["request_id"]);
                self.drop_matching(|question| {
                    matches!(question, Question::Permission { request_id, .. } if *request_id == settled)
                });
                let allowed = p["resolution"]
                    .as_str()
                    .is_some_and(|r| r.starts_with("allow"));
                let id = text(&p["tool_call_id"]);
                if let Some(child) = p["child_session_id"].as_str() {
                    // A subagent's calls run out of this stream: their end is never seen here.
                    let status = if allowed { "ok" } else { "denied" };
                    let note = "Run by a subagent; its output is not shown here.";
                    self.settle(&format!("{child}/{id}"), status, note);
                } else if !allowed {
                    // Only an allowed call runs and reports its own end.
                    self.settle(&id, "interrupted", "");
                }
            }
            "agent.yield" => {
                if p["kind"] == "budget" {
                    self.stop_reason = "max_turn_requests";
                }
                self.question(Question::Ask(p.clone()));
            }
            "turn.end" => match p["outcome"].as_str() {
                Some("interrupted") => self.stop_reason = "cancelled",
                Some("error") => {
                    self.turn_error = Some(text(&p["error"]["message"]));
                }
                _ => {}
            },
            "agent.state" => {
                let state = text(&p["to"]);
                self.running = state == "running";
                // A permission or a form keeps the prompt open: the turn goes on once answered.
                let waiting = state == "yielded" && self.questions.iter().any(|q| q.0.is_some());
                let cancelled = p["reason"] == "cancelled";
                let ours = self
                    .prompt
                    .as_ref()
                    .is_some_and(|prompt| prompt.started || prompt.cancelled && cancelled);
                if !self.running && !waiting && ours {
                    self.finish(self.stop_reason);
                }
            }
            _ => {}
        }
    }

    pub(super) fn settle(&mut self, id: &str, status: &str, output: &str) {
        let Some((call, shown)) = self.calls.remove(id) else {
            return;
        };
        if !shown {
            self.update(call.clone());
        }
        self.update(translate::tool_result(
            id,
            status,
            output,
            call["content"][0]["type"] == "diff",
        ));
    }
}
