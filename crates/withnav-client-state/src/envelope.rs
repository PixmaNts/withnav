//! `EventEnvelope` → conversation projection. Replaying durable events (no `llm.delta`) must give
//! the same `conversation.blocks` as the live stream.
//!
//! Tool lifecycle: a tool is *planned* (`llm.response`, status `None`, not in `pending_tools`),
//! *running* (`tool.pre_call`, status `None`, in `pending_tools`) and then settled by
//! `tool.post_call`. Planned tools never pre-called are settled as `Interrupted` at `turn.end`
//! (`done`, `yielded`, `interrupted`, `error`; an `ask` without a pre/post pair becomes `Ok` on
//! `yielded`, its question is shown by the yield block) and at `session.end`; running tools at `turn.end`
//! (`interrupted`, `error`) and `session.end`. No new state: `Interrupted` is reused. Streamed tool-call fragments are never rendered ("preparing" is not shown): they
//! are only buffered per index until the step's `llm.response` replaces them.
//! `session.end` also settles every still-open permission prompt as `cancelled`: a closed session
//! takes no answer, and an isolated end (a replay gap, a capture that lost the server's own
//! `permission.resolved cancelled`) must not leave a prompt answerable. Settled and stale prompts
//! keep what the stream said.
use crate::{
    ProtocolError,
    children::{ChildAgent, ChildStatus},
    command::{goal_note_line, outcome_text, remembered_line, tokens},
    conversation::{
        Activity, Block, BlockKind, PermissionPrompt, PermissionReview, QuestionPrompt,
        ReviewState, SecretPrompt, SecretState, block,
    },
    projection::{
        SessionState, apply_selection, clear_answered, keep_bypass, keep_newer_context,
        keep_newer_mcp, set_variant_offer, settle_model_op,
    },
    text::strip_controls,
};
use serde::Deserialize;
use serde_json::Value;
use withnav_client_api::{
    attachment::{ImageRef, human_size},
    event::{EventEnvelope, EventKind, McpStatus},
    protocol::{ModelChanged, ModelEntry},
    provider::{AssistantMessage, StreamDelta, ToolCall, Usage},
    tools::{AskAnswer, AskChoices, ToolStatus},
};

type StepKey = (String, String, String);

#[derive(Deserialize)]
struct DeltaPayload {
    turn_id: String,
    step_id: String,
    delta: StreamDelta,
}
#[derive(Deserialize)]
struct ResponsePayload {
    turn_id: String,
    step_id: String,
    message: AssistantMessage,
    usage: Option<Usage>,
}

/// Fields to merge into a tool block; `None` keeps what is already there.
#[derive(Default)]
struct ToolPatch {
    name: Option<String>,
    args: Option<Value>,
    status: Option<ToolStatus>,
    output: Option<String>,
    metadata: Option<Value>,
    duration_ms: Option<u64>,
    exit_code: Option<i32>,
}

/// What `apply_envelope` reads from the client around the projection it updates.
pub struct EnvelopeContext<'a> {
    /// The conversation's own session id, or the one being resumed.
    pub own_session: Option<&'a str>,
    /// Whether the transcript is read-only (an archive or a child's view).
    pub read_only: bool,
    /// The primary agent the server reported as default, when known.
    pub default_agent: Option<&'a str>,
    /// The model catalogue, for the context window of a newly selected model.
    pub catalog: &'a [ModelEntry],
    /// The service-wide MCP gauge, shared by every conversation.
    pub mcp: &'a mut Option<McpStatus>,
}

/// Numbers the images of one event and shows each as a notice under it. A value that is not a
/// list shows nothing; an item that is not a reference is skipped, so one malformed item does not
/// hide the valid images beside it.
fn push_images(s: &mut SessionState, seq: u64, value: &Value) {
    let Some(items) = value.as_array() else {
        return;
    };
    let images = items
        .iter()
        .filter_map(|item| ImageRef::deserialize(item).ok());
    for (i, image) in images.enumerate() {
        let mut chip = format!(
            "image {}: {}",
            s.conversation.images.len() + 1,
            strip_controls(&image.name)
        );
        if image.width > 0 && image.height > 0 {
            chip.push_str(&format!(", {}x{}", image.width, image.height));
        }
        if image.size > 0 {
            chip.push_str(&format!(", {}", human_size(image.size)));
        }
        chip.push_str(&format!(
            " (/image {} to open)",
            s.conversation.images.len() + 1
        ));
        s.conversation.images.push(image);
        s.conversation
            .blocks
            .push(block(format!("image:{seq}:{i}"), BlockKind::Notice(chip)));
    }
}

pub fn apply_envelope(
    s: &mut SessionState,
    e: EventEnvelope,
    ctx: EnvelopeContext<'_>,
) -> Result<(), ProtocolError> {
    if e.schema_version != 1 {
        return Err(ProtocolError(format!(
            "unsupported schema {}",
            e.schema_version
        )));
    }
    if s.last_applied_seq.is_some_and(|seq| e.seq <= seq) {
        return Ok(());
    }
    s.last_applied_seq = Some(e.seq);
    let kind = EventKind::from_wire(&e.kind);
    let bad = || ProtocolError(format!("malformed {} payload", e.kind));
    let actor = e.actor_id.clone();
    if e.kind == "session.bypass" {
        let enabled = e.payload["enabled"].as_bool().ok_or_else(bad)?;
        if e.seq > s.bypass_seq {
            keep_bypass(s, enabled, e.seq);
        }
        return Ok(());
    }
    // A gauge of the whole service, ordered by its own revision, not by this stream's seq. A
    // payload this client cannot read is left aside: it is not worth a resync.
    if kind == Some(EventKind::McpStatus) {
        if let Ok(snapshot) = serde_json::from_value(e.payload) {
            keep_newer_mcp(ctx.mcp, snapshot);
        }
        return Ok(());
    }
    if matches!(
        e.kind.as_str(),
        "subagent.spawned" | "subagent.done" | "subagent.watchdog"
    ) {
        let v = &e.payload;
        let own = ctx.own_session;
        if e.kind != "subagent.watchdog"
            && (v["parent_session_id"].as_str() != own || own.is_none())
        {
            return Ok(());
        }
        let id = v["child_session_id"].as_str().ok_or_else(bad)?;
        let at = s
            .children
            .iter()
            .position(|c| c.session_id == id)
            .unwrap_or_else(|| {
                s.children.push(ChildAgent {
                    session_id: id.into(),
                    ..Default::default()
                });
                s.children.len() - 1
            });
        let child = &mut s.children[at];
        if let Some(agent) = v["agent"].as_str() {
            child.name = strip_controls(agent);
        }
        if let Some(goal) = v["goal"].as_str() {
            child.goal = strip_controls(goal);
        }
        if let Some(delivery) = v["delivery"].as_str() {
            child.delivery = Some(strip_controls(delivery));
        }
        let initialized = child.child_seq.is_some()
            || child.status.terminal()
            || child.event_seq.is_some_and(|seq| seq >= e.seq);
        child.reason = v["reason"].as_str().map(strip_controls);
        child.event_seq = Some(e.seq);
        child.status = match e.kind.as_str() {
            "subagent.spawned" if !initialized => ChildStatus::Running,
            "subagent.spawned" => child.status,
            "subagent.done" => ChildStatus::from_wire(v["outcome"].as_str().ok_or_else(bad)?),
            _ if !child.status.terminal() => match v["verdict"].as_str() {
                Some("doubt" | "stuck") => ChildStatus::Doubt,
                Some("budget") => ChildStatus::OutOfSteps,
                Some("active") if child.status == ChildStatus::Doubt => ChildStatus::Running,
                _ => child.status,
            },
            _ => child.status,
        };
        if e.kind == "subagent.done" {
            let text = format!(
                "subagent {} · {} · {} · alt+s open transcript",
                child.name,
                child.status.label(),
                child
                    .goal
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(100)
                    .collect::<String>()
            );
            s.conversation
                .blocks
                .push(block(e.seq.to_string(), BlockKind::Notice(text)));
        }
        return Ok(());
    }
    match kind {
        Some(EventKind::SessionStart) => s.activity = Activity::Idle,
        Some(EventKind::SessionEnd) => {
            s.conversation.pending_tool_fragments.clear();
            s.bypass = false;
            s.bypass_seq = s.bypass_seq.max(e.seq);
            s.watchdog_paused = false;
            s.pause_token = None;
            s.activity = Activity::Stopped;
            // A stopped session switches nothing after its turn.
            s.model_switch = None;
            s.conversation.current_turn = None;
            let mut cancelled: Vec<String> = Vec::new();
            for b in &mut s.conversation.blocks {
                interrupt_block(b);
                // An isolated `session.end` (a replay gap or a capture that lost
                // the server's own `permission.resolved cancelled`) must not
                // leave a prompt answerable: the session is closed and every
                // answer endpoint is gone. Settled prompts keep their history.
                if let BlockKind::Permission(p) = &mut b.kind
                    && p.is_open()
                {
                    p.resolution = Some("cancelled".into());
                    let id = b.id.clone();
                    s.conversation.open_permissions.retain(|open| open != &id);
                    cancelled.push(p.request_id.clone());
                }
            }
            for request_id in cancelled {
                clear_answered(s, &request_id);
            }
        }
        Some(EventKind::MessageReceived) => {
            let v = e.payload;
            let source = v["source"].as_str().ok_or_else(bad)?.to_string();
            let text = v["content"].as_str().ok_or_else(bad)?;
            if let Ok(note) = serde_json::from_value::<withnav_client_api::secrets::SecretNote>(
                v["secret"].clone(),
            ) {
                // The host's answer to a secret request settles its prompt: no Captain bubble.
                let settled = s
                    .conversation
                    .blocks
                    .iter_mut()
                    .any(|block| match &mut block.kind {
                        BlockKind::Secret(p) if Some(&p.call_id) == note.request_id.as_ref() => {
                            p.sending = false;
                            p.state = match note.outcome {
                                withnav_client_api::secrets::SecretOutcome::Stored => {
                                    SecretState::Stored {
                                        scope: note.scope.unwrap_or_default(),
                                        expires_at: note.expires_at.clone(),
                                    }
                                }
                                withnav_client_api::secrets::SecretOutcome::Declined => {
                                    SecretState::Declined
                                }
                            };
                            true
                        }
                        _ => false,
                    });
                if !settled {
                    s.conversation.blocks.push(block(
                        e.seq.to_string(),
                        BlockKind::Notice(format!(
                            "secret ${} {}",
                            strip_controls(&note.name),
                            match note.outcome {
                                withnav_client_api::secrets::SecretOutcome::Stored => "provided",
                                withnav_client_api::secrets::SecretOutcome::Declined => "declined",
                            }
                        )),
                    ));
                }
                return Ok(());
            }
            if withnav_client_api::command::is_captain_source(&source) {
                // A written answer settles a waiting secret request: the agent reads the text.
                for block in &mut s.conversation.blocks {
                    if let BlockKind::Secret(p) = &mut block.kind
                        && p.is_open()
                    {
                        p.state = SecretState::Declined;
                        p.sending = false;
                    }
                }
            }
            if let Ok(answer) = serde_json::from_value::<AskAnswer>(v["answer"].clone()) {
                for block in &mut s.conversation.blocks {
                    if let BlockKind::Question(prompt) = &mut block.kind
                        && prompt.call_id == answer.question_call_id
                    {
                        prompt.answer = Some(answer.clone());
                        prompt.sending = false;
                    }
                }
            }
            s.conversation.blocks.push(block(
                e.seq.to_string(),
                BlockKind::Message {
                    source,
                    text: strip_controls(text),
                },
            ));
            push_images(s, e.seq, &v["images"]);
            if matches!(
                v["selected_skill"]["origin"].as_str(),
                Some("driver" | "captain")
            ) && let Some(name) = v["selected_skill"]["name"].as_str()
            {
                s.conversation.blocks.push(block(
                    format!("skill:{}", e.seq),
                    BlockKind::Notice(format!(
                        "skill: {} · selected by Captain",
                        strip_controls(name)
                    )),
                ));
            }
        }
        Some(EventKind::TurnStart) => {
            s.conversation.pending_tool_fragments.clear();
            s.watchdog_paused = false;
            s.pause_token = None;
            let v = e.payload;
            s.conversation.current_turn = Some(v["turn_id"].as_str().ok_or_else(bad)?.into());
            s.activity = Activity::Running;
        }
        Some(EventKind::LlmDelta) => {
            let p: DeltaPayload = serde_json::from_value(e.payload).map_err(|_| bad())?;
            let key = (actor, p.turn_id.clone(), p.step_id.clone());
            s.conversation.current_step = Some(key.clone());
            let id = step_block_id(s, &key, &p.step_id);
            let (mut text, mut thinking) = existing_step(&s.conversation.blocks, &id);
            match p.delta {
                StreamDelta::Text { text: t } => text.push_str(&strip_controls(&t)),
                StreamDelta::Thinking { text: t } => thinking.push_str(&strip_controls(&t)),
                StreamDelta::ToolCallStarted { index, .. } => {
                    s.conversation
                        .pending_tool_fragments
                        .entry(index.to_string())
                        .or_default();
                }
                StreamDelta::ToolCallArgs { index, fragment } => s
                    .conversation
                    .pending_tool_fragments
                    .entry(index.to_string())
                    .or_default()
                    .push_str(&fragment),
            }
            upsert(
                &mut s.conversation.blocks,
                id,
                BlockKind::AssistantStep {
                    text,
                    thinking,
                    revision: e.seq,
                },
            );
        }
        Some(EventKind::LlmResponse) => {
            let p: ResponsePayload = serde_json::from_value(e.payload).map_err(|_| bad())?;
            let key = (actor, p.turn_id.clone(), p.step_id.clone());
            let id = step_block_id(s, &key, &p.step_id);
            s.conversation.pending_tool_fragments.clear();
            s.conversation.last_response_step = Some(key.clone());
            s.conversation
                .step_turns
                .insert(key.clone(), p.turn_id.clone());
            upsert(
                &mut s.conversation.blocks,
                id,
                BlockKind::AssistantStep {
                    text: strip_controls(&p.message.text),
                    thinking: strip_controls(&p.message.thinking),
                    revision: e.seq,
                },
            );
            for ToolCall {
                id: call_id,
                name,
                args,
                ..
            } in p.message.tool_calls
            {
                let patch = ToolPatch {
                    name: Some(name),
                    args: Some(args),
                    ..Default::default()
                };
                tool_merge(s, &key.0, &p.turn_id, call_id, patch);
            }
            if let Some(u) = p.usage.or(p.message.usage) {
                count_usage(s, key, u)
            }
        }
        Some(EventKind::ToolPreCall) => {
            let v = e.payload;
            let id = v["tool_call_id"].as_str().ok_or_else(bad)?.to_string();
            let name = v["name"].as_str().ok_or_else(bad)?.to_string();
            let turn = s.conversation.current_turn.clone().unwrap_or_default();
            s.conversation
                .pending_tools
                .entry(id.clone())
                .or_insert_with(|| turn.clone());
            let patch = ToolPatch {
                name: Some(name),
                args: Some(v["args"].clone()).filter(|a| !a.is_null()),
                metadata: v
                    .get("permission_gate")
                    .filter(|g| g.is_object())
                    .map(|g| serde_json::json!({"permission_gate":g})),
                ..Default::default()
            };
            tool_merge(s, &actor, &turn, id, patch);
        }
        Some(EventKind::ToolPostCall) => {
            let v = e.payload;
            let id = v["tool_call_id"].as_str().ok_or_else(bad)?.to_string();
            let status: ToolStatus =
                serde_json::from_value(v["status"].clone()).map_err(|_| bad())?;
            let meta = v["metadata"].clone();
            let turn = s
                .conversation
                .pending_tools
                .get(&id)
                .cloned()
                .or_else(|| s.conversation.current_turn.clone())
                .unwrap_or_default();
            let patch = ToolPatch {
                name: v["name"].as_str().map(str::to_string),
                status: Some(status),
                output: Some(strip_controls(v["output"].as_str().unwrap_or(""))),
                duration_ms: meta["duration_ms"].as_u64(),
                exit_code: meta["exit_code"].as_i64().map(|x| x as i32),
                metadata: Some(meta),
                ..Default::default()
            };
            tool_merge(s, &actor, &turn, id, patch);
            push_images(s, e.seq, &v["metadata"]["images"]);
        }
        Some(EventKind::AgentYield) => {
            let v = e.payload;
            s.watchdog_paused = v["kind"] == "watchdog" || v["kind"] == "budget";
            s.pause_token = v["details"]
                .get("pause_token")
                .and_then(|token| serde_json::from_value(token.clone()).ok());
            let q = v["question"].as_str().ok_or_else(bad)?;
            let budget = v["kind"].as_str() == Some("budget");
            let child = ctx.read_only;
            s.activity = if budget {
                Activity::OutOfSteps
            } else {
                Activity::AwaitingUser
            };
            s.conversation.blocks.push(block(
                e.seq.to_string(),
                if budget {
                    let limit = v["details"]["limit"]
                        .as_u64()
                        .map(|limit| format!(" (limit: {limit})"))
                        .unwrap_or_default();
                    let next = if child {
                        "alt+c continue"
                    } else {
                        "send a message to continue"
                    };
                    BlockKind::Notice(format!("Out of steps{limit} · {next}"))
                } else if v["kind"] == "watchdog" {
                    BlockKind::Notice(format!("Watchdog pause · {}", strip_controls(q)))
                } else if let (Some(call_id), Some(request)) = (
                    v["question_call_id"]
                        .as_str()
                        .filter(|_| v["kind"] == "secret"),
                    secret_request(&v["details"]),
                ) {
                    BlockKind::Secret(SecretPrompt {
                        call_id: call_id.into(),
                        request,
                        agent: s.agent.clone().filter(|a| !a.is_empty()),
                        state: SecretState::Pending,
                        last4: None,
                        sending: false,
                        error: None,
                    })
                } else {
                    match (
                        v["question_call_id"].as_str(),
                        serde_json::from_value::<AskChoices>(v["choices"].clone()),
                    ) {
                        (Some(call_id), Ok(choices)) => BlockKind::Question(QuestionPrompt {
                            text: strip_controls(q),
                            call_id: call_id.into(),
                            choices,
                            answer: None,
                            cursor: 0,
                            selected: vec![],
                            sending: false,
                            dismissed: false,
                            custom: false,
                            error: None,
                        }),
                        _ => BlockKind::YieldQuestion(strip_controls(q)),
                    }
                },
            ));
        }
        Some(EventKind::TurnEnd) => {
            s.conversation.pending_tool_fragments.clear();
            let v = e.payload;
            let outcome = v["outcome"].as_str().unwrap_or("");
            if outcome != "yielded" {
                s.watchdog_paused = false;
                s.pause_token = None;
            }
            s.activity = match outcome {
                "yielded" if s.activity == Activity::OutOfSteps => Activity::OutOfSteps,
                "yielded" => Activity::AwaitingUser,
                "interrupted" | "done" | "error" => Activity::Idle,
                _ => s.activity,
            };
            let turn = v["turn_id"].as_str().map(str::to_string);
            if let Some(error) = v.get("error").filter(|x| x.is_object()) {
                let code = error["code"].as_str().unwrap_or("error");
                let message = error["message"].as_str().unwrap_or("");
                s.conversation.blocks.push(block(
                    format!("error:{}", e.seq),
                    BlockKind::Error(error_text(code, message)),
                ));
            } else if outcome == "interrupted" {
                s.conversation.blocks.push(block(
                    format!("notice:{}", e.seq),
                    BlockKind::Notice("turn interrupted".into()),
                ));
            }
            if let Some(u) = v
                .get("usage")
                .and_then(|x| serde_json::from_value::<Usage>(x.clone()).ok())
            {
                // Fallback for a final step that reported no usage of its own.
                if let Some(key) = s.conversation.last_response_step.clone()
                    && turn.as_deref().is_none_or(|t| key.1 == t)
                    && !s.conversation.counted_steps.contains(&key)
                {
                    count_usage(s, key, u);
                }
            }
            if let Some(t) = &turn {
                let uncounted = s
                    .conversation
                    .step_turns
                    .iter()
                    .any(|(k, v)| v == t && !s.conversation.counted_steps.contains(k));
                s.conversation.missing_usage |= uncounted;
                settle_turn_tools(s, &actor, t, outcome);
            }
        }
        Some(EventKind::PermissionRequested) => {
            let v = e.payload;
            let child = v["child_session_id"].as_str();
            let child_name = child
                .and_then(|id| s.children.iter().find(|c| c.session_id == id))
                .map(|c| c.name.clone());
            if let Some(child) = child.and_then(|id| {
                s.children
                    .iter_mut()
                    .find(|c| c.session_id == id && !c.status.terminal() && c.child_seq.is_none())
            }) {
                child.status = ChildStatus::Permission;
                child.event_seq = Some(e.seq);
            }
            let text = |value: &Value| -> Result<String, ProtocolError> {
                Ok(strip_controls(value.as_str().ok_or_else(bad)?))
            };
            let request_id = text(&v["request_id"])?;
            let id = format!("permission:{request_id}");
            if s.conversation.blocks.iter().any(|b| b.id == id) {
                return Ok(());
            }
            let prompt = PermissionPrompt {
                always_label: v["always_label"].as_str().map(strip_controls),
                skill_script: serde_json::from_value(v["skill_script"].clone()).ok(),
                child_session_id: child.map(str::to_string),
                request_id,
                tool_call_id: text(&v["tool_call_id"])?,
                tool: text(&v["tool"])?,
                arguments: text(&v["arguments"])?,
                scope_kind: text(&v["scope"]["kind"])?,
                scope: text(&v["scope"]["value"])?,
                agent: strip_controls(v["agent"].as_str().unwrap_or_default()),
                reason: strip_controls(&match child {
                    Some(child) => format!(
                        "subagent {}: {}",
                        child_name
                            .as_deref()
                            .filter(|name| !name.is_empty())
                            .unwrap_or(child),
                        v["reason"].as_str().unwrap_or_default()
                    ),
                    None => v["reason"].as_str().unwrap_or_default().to_string(),
                }),
                resolution: None,
                message: None,
                always_saved: true,
                stale: false,
                call_digest: v["call_digest"].as_str().map(strip_controls),
                turn_id: v["turn_id"].as_str().map(strip_controls),
                review: None,
                approved_by: None,
                review_cancelled: false,
            };
            // A fresh request for the call just approved (it now lands
            // elsewhere) replaces that prompt instead of adding a second one.
            let retarget = s
                .conversation
                .blocks
                .iter()
                .rposition(|b| matches!(&b.kind, BlockKind::Permission(_)))
                .filter(|&at| {
                    matches!(
                        &s.conversation.blocks[at].kind,
                        BlockKind::Permission(old) if old.tool_call_id == prompt.tool_call_id
                            && old.resolution.as_deref().is_none_or(|r| r.starts_with("allow"))
                    )
                })
                .filter(|_| child.is_none())
                .filter(|_| {
                    let tool_id = format!("tool:{}", prompt.tool_call_id);
                    !s.conversation.blocks.iter().any(|b| {
                        b.id == tool_id
                            && matches!(
                                &b.kind,
                                BlockKind::ToolCall {
                                    status: Some(_),
                                    ..
                                }
                            )
                    })
                });
            s.conversation.open_permissions.push(id.clone());
            match retarget {
                Some(at) => {
                    let old = std::mem::replace(
                        &mut s.conversation.blocks[at],
                        block(id, BlockKind::Permission(prompt)),
                    );
                    s.conversation
                        .open_permissions
                        .retain(|open| open != &old.id);
                }
                None => s
                    .conversation
                    .blocks
                    .push(block(id, BlockKind::Permission(prompt))),
            }
            if child.is_none() {
                s.activity = Activity::AwaitingUser;
            }
        }
        Some(EventKind::PermissionReview) => {
            let v = e.payload;
            let Some(request_id) = v["request_id"].as_str() else {
                return Err(bad());
            };
            let Some(state) = review_state(v["state"].as_str()) else {
                return Ok(());
            };
            let id = format!("permission:{request_id}");
            // A late review of a request that already ended changes nothing.
            if let Some(Block {
                kind: BlockKind::Permission(prompt),
                ..
            }) = s.conversation.blocks.iter_mut().find(|b| b.id == id)
                && prompt.is_open()
            {
                prompt.review = Some(PermissionReview {
                    state,
                    conclusion: review_text(&v["conclusion"]),
                    basis: review_text(&v["basis"]),
                    consequence: review_text(&v["consequence"]),
                });
            }
        }
        Some(EventKind::PermissionResolved) => {
            let v = e.payload;
            if let Some(child) = v["child_session_id"].as_str().and_then(|id| {
                s.children
                    .iter_mut()
                    .find(|c| c.session_id == id && !c.status.terminal() && c.child_seq.is_none())
            }) {
                child.status = ChildStatus::Running;
                child.event_seq = Some(e.seq);
            }
            let request_id = v["request_id"].as_str().ok_or_else(bad)?;
            let resolution = strip_controls(v["resolution"].as_str().ok_or_else(bad)?);
            let id = format!("permission:{request_id}");
            s.conversation.open_permissions.retain(|open| open != &id);
            clear_answered(s, request_id);
            if let Some(Block {
                kind: BlockKind::Permission(prompt),
                ..
            }) = s.conversation.blocks.iter_mut().find(|b| b.id == id)
            {
                prompt.always_saved = v["always_saved"].as_bool() != Some(false);
                prompt.message = v["message"]
                    .as_str()
                    .or(v["always_error"].as_str())
                    .map(strip_controls);
                prompt.resolution = Some(resolution.clone());
                let approved_by = v["approved_by"].as_str().map(strip_controls);
                match approved_by.as_deref() {
                    Some("metacognition") => {
                        prompt.review = Some(PermissionReview {
                            state: ReviewState::Allowed,
                            conclusion: review_text(&v["review"]["conclusion"]),
                            basis: review_text(&v["review"]["basis"]),
                            consequence: review_text(&v["review"]["consequence"]),
                        });
                    }
                    // The Captain answered while the review still ran: it was stopped, not
                    // finished. A stopped turn or a restart is not an answer.
                    Some("captain")
                        if prompt
                            .review
                            .as_ref()
                            .is_some_and(|r| r.state == ReviewState::Reviewing) =>
                    {
                        prompt.review_cancelled = true;
                    }
                    _ => {}
                }
                prompt.approved_by = approved_by;
            }
            let call_id = strip_controls(v["tool_call_id"].as_str().unwrap_or_default());
            if v["child_session_id"].is_null() {
                settle_held_tools(s, &call_id, &resolution);
            }
        }
        Some(EventKind::ContextCompacted) => {
            let v = e.payload;
            s.conversation.last_compaction = serde_json::from_value(v.clone()).ok();
            let tokens = |key: &str| tokens(v[key].as_u64().unwrap_or(0));
            let writer = v["written_by"]["model"]
                .as_str()
                .map(|model| format!(" by {}", strip_controls(model)))
                .unwrap_or_default();
            s.conversation.blocks.push(block(
                format!("notice:{}", e.seq),
                BlockKind::Notice(format!(
                    "context compacted{writer}: ~{} -> ~{}",
                    tokens("estimate_before"),
                    tokens("estimate_after")
                )),
            ));
        }
        Some(EventKind::ContextCompacting) => {
            s.conversation.blocks.push(block(
                format!("notice:{}", e.seq),
                BlockKind::Notice(format!(
                    "Compacting… {}/{}",
                    e.payload["pass"], e.payload["total"]
                )),
            ));
        }
        Some(EventKind::ModelChanged) => {
            let changed: ModelChanged = serde_json::from_value(e.payload).map_err(|_| bad())?;
            let new = &changed.new;
            let current = s.model_seq.is_none_or(|held| e.seq >= held);
            if current {
                apply_selection(s, new.clone(), e.seq, Some(changed.window), ctx.catalog);
                s.model_switch = s
                    .model_switch
                    .take()
                    .filter(|pending| pending.agent == new.agent);
            }
            // Only the switch this selection came from stops waiting.
            if let Some(op) = changed.operation_id {
                settle_model_op(s, &op.to_string());
            }
            if changed.reason != "initial" {
                let from = changed
                    .previous
                    .as_ref()
                    .map(|p| strip_controls(&p.selection.model))
                    .unwrap_or_else(|| "—".into());
                let mut text = format!("model: {from} → {}", strip_controls(&new.selection.model));
                if let Some(variant) = &s.variant {
                    text.push_str(&format!(" · {variant}"));
                }
                text.push_str(&format!(" · {}", tokens(changed.window)));
                s.conversation
                    .blocks
                    .push(block(format!("notice:{}", e.seq), BlockKind::Notice(text)));
            }
        }
        Some(EventKind::SessionAgentChanged) => { /* Secondary notification: model.changed owns the complete selection. */
        }
        Some(EventKind::CommandResult) => {
            let v = e.payload;
            if v["name"] == "watchdog" {
                if v["data"]["resolution"].is_string() {
                    let token = serde_json::from_value(v["data"]["pause_token"].clone()).ok();
                    if s.pause_token == token {
                        s.watchdog_paused = false;
                        s.pause_token = None;
                        s.activity = Activity::Idle;
                    }
                }
                let text = v["data"]["message"].as_str().ok_or_else(bad)?;
                s.conversation.blocks.push(block(
                    e.seq.to_string(),
                    BlockKind::Notice(strip_controls(text)),
                ));
                return Ok(());
            }
            let name = v["name"].as_str().ok_or_else(bad)?.to_string();
            let ok = v["ok"].as_bool().ok_or_else(bad)?;
            // `/model`: the result of an operation settles the switch waiting on it (a deferred
            // acceptance excepted: that one keeps waiting). A switch already made shows as its
            // `model.changed` notice; a refusal says why, in the block below.
            if name == "model" {
                let data = v.get("data").filter(|d| !d.is_null());
                let deferred = ok
                    && data.is_some_and(|d| {
                        d["accepted"].as_bool() == Some(true) && d["applies"] == "after_turn"
                    });
                let made = ok && data.is_some_and(|d| d["changed"].as_bool() == Some(true));
                let op = v["operation_id"].as_str().map(str::to_string);
                if let (false, Some(op)) = (deferred, op.as_deref()) {
                    settle_model_op(s, op);
                }
                if made {
                    return Ok(());
                }
                if deferred {
                    // This tab's own switch, accepted: it waits for its operation (a replay of
                    // an acceptance already settled marks nothing).
                    let settled = op.as_ref().is_some_and(|o| s.settled_model_ops.contains(o));
                    if let Some(m) = s.model_switch.as_mut()
                        && op.is_some()
                        && m.operation_id == op
                        && !settled
                    {
                        m.deferred = true;
                    }
                    // Named only when it is this tab's switch, known by its operation id, or
                    // when the server names the model_id; otherwise (another client's switch, or
                    // one whose answer has not arrived) the line stays generic.
                    let target = data
                        .and_then(|d| d["model"].as_str())
                        .map(str::to_string)
                        .or_else(|| {
                            s.model_switch
                                .as_ref()
                                .filter(|m| op.is_some() && m.operation_id == op)
                                .map(|m| m.model_id.clone())
                        });
                    let text = match target {
                        Some(model_id) => format!("switches to {model_id} after this turn"),
                        None => "model switch accepted, applies after this turn".into(),
                    };
                    s.conversation.blocks.push(block(
                        e.seq.to_string(),
                        BlockKind::Command {
                            name,
                            ok,
                            text: strip_controls(&text),
                        },
                    ));
                    return Ok(());
                }
            }
            // `/variant` answers with the variant in use, after a change or not.
            if name == "variant"
                && ok
                && s.model_seq.is_none_or(|held| e.seq >= held)
                && v["data"]["agent"].as_str() == Some(s.agent_name_or(ctx.default_agent))
                && v["data"]["model"].as_str() == s.selected_model_id.as_deref()
                && let Some(data) = v.get("data")
            {
                if let Some(variant) = data.get("variant") {
                    s.variant = variant.as_str().map(strip_controls);
                    s.variant_seq = Some(e.seq);
                    s.model_seq = Some(e.seq);
                    s.variant_source = v["data"]["variant_source"]
                        .as_str()
                        .map(strip_controls)
                        .unwrap_or_default();
                    let variant = s.variant.clone();
                    let source = s.variant_source.clone();
                    if let Some(effective) = s.effective.as_mut() {
                        effective.selection.variant = variant;
                        effective.selection.variant_source = source;
                    }
                }
                set_variant_offer(s, data);
            }
            // A line of its own, not a command's output: what `/remember` stored, and the note a
            // goal check queued (a check without one adds nothing: the panel reads its result).
            let line = v
                .get("data")
                .filter(|_| ok)
                .and_then(|d| match name.as_str() {
                    "remember" => remembered_line(d),
                    "goal_check" => goal_note_line(d),
                    _ => None,
                });
            if let Some(line) = line {
                s.conversation.blocks.push(block(
                    e.seq.to_string(),
                    BlockKind::Notice(strip_controls(&line)),
                ));
                return Ok(());
            }
            if ok && name == "goal_check" {
                return Ok(());
            }
            let text = outcome_text(
                &name,
                ok,
                v.get("data").filter(|d| !d.is_null()),
                v["error"].as_str(),
            );
            s.conversation.blocks.push(block(
                e.seq.to_string(),
                BlockKind::Command {
                    name,
                    ok,
                    text: strip_controls(&text),
                },
            ));
        }
        Some(EventKind::ContextUpdated) => {
            let snapshot = serde_json::from_value(e.payload).map_err(|_| bad())?;
            keep_newer_context(s, snapshot);
        }
        Some(EventKind::AgentState) => {
            s.activity = match e.payload["to"].as_str().unwrap_or("") {
                "running" => Activity::Running,
                "yielded" if s.activity == Activity::OutOfSteps => Activity::OutOfSteps,
                "yielded" => Activity::AwaitingUser,
                "idle" => Activity::Idle,
                _ => s.activity,
            };
        }
        _ => {}
    }
    Ok(())
}

/// `code: message` with terminal controls removed, whitespace collapsed and the length capped.
fn error_text(code: &str, message: &str) -> String {
    const MAX_CHARS: usize = 300;
    let clean = strip_controls(&format!("{code}: {message}"));
    let flat = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= MAX_CHARS {
        return flat;
    }
    let mut cut: String = flat.chars().take(MAX_CHARS).collect();
    cut.push('…');
    cut
}

fn step_block_id(s: &mut SessionState, key: &StepKey, step_id: &str) -> String {
    s.conversation
        .step_blocks
        .entry(key.clone())
        .or_insert_with(|| format!("step:{step_id}"))
        .clone()
}

fn existing_step(blocks: &[Block], id: &str) -> (String, String) {
    for b in blocks {
        if let (true, BlockKind::AssistantStep { text, thinking, .. }) = (b.id == id, &b.kind) {
            return (text.clone(), thinking.clone());
        }
    }
    Default::default()
}

fn upsert(v: &mut Vec<Block>, id: String, kind: BlockKind) {
    if let Some(b) = v.iter_mut().find(|b| b.id == id) {
        b.kind = kind
    } else {
        v.push(block(id, kind))
    }
}

fn count_usage(s: &mut SessionState, key: StepKey, u: Usage) {
    if s.conversation.counted_steps.insert(key.clone()) {
        s.conversation.session_tokens =
            Some(s.conversation.session_tokens.unwrap_or(0) + u.total_tokens);
        s.conversation.usage_by_step.insert(key, u);
    }
    s.conversation.context_tokens = Some(u.prompt_tokens);
    s.conversation.completion_tokens = Some(u.completion_tokens);
}

fn interrupt_block(b: &mut Block) {
    set_tool_status_if_pending(b, ToolStatus::Interrupted);
}

fn set_tool_status_if_pending(b: &mut Block, value: ToolStatus) {
    if let BlockKind::ToolCall { status, .. } = &mut b.kind
        && status.is_none()
    {
        *status = Some(value);
    }
}

/// Settles the unfinished tools of `(actor, turn)` per the module rules.
fn settle_turn_tools(s: &mut SessionState, actor: &str, turn: &str, outcome: &str) {
    let all = matches!(outcome, "interrupted" | "error");
    if !all && !matches!(outcome, "done" | "yielded") {
        return;
    }
    let yielded = outcome == "yielded";
    let ids = s
        .conversation
        .tools_by_turn
        .get(&(actor.to_string(), turn.to_string()))
        .cloned()
        .unwrap_or_default();
    // A turn that yields for a permission holds its gated call and the calls behind it: they run
    // (or not) once the request is answered, so none of them is settled here.
    if yielded && ids.iter().any(|id| open_permission_for(s, id)) {
        return;
    }
    for id in ids {
        if all || !s.conversation.pending_tools.contains_key(&id) {
            let bid = format!("tool:{id}");
            if let Some(b) = s.conversation.blocks.iter_mut().find(|b| b.id == bid) {
                // An `ask` has no pre/post pair: yielding is its execution, the question shows in
                // the yield block.
                if let BlockKind::ToolCall { name, status, .. } = &mut b.kind
                    && yielded
                    && name == "ask"
                    && status.is_none()
                {
                    *status = Some(ToolStatus::Ok);
                    continue;
                }
                interrupt_block(b);
            }
        }
    }
}

/// The review state a `permission.review` names; `None` for one this client does not know.
fn review_state(state: Option<&str>) -> Option<ReviewState> {
    match state? {
        "reviewing" => Some(ReviewState::Reviewing),
        "wait" => Some(ReviewState::Wait),
        "unavailable" => Some(ReviewState::Unavailable),
        "held" => Some(ReviewState::Held),
        _ => None,
    }
}

/// One of a review's short texts, drawn on the terminal: control characters are removed first.
fn review_text(value: &Value) -> Option<String> {
    value
        .as_str()
        .map(strip_controls)
        .filter(|text| !text.is_empty())
}

/// Whether an open permission request holds the tool call `call_id`.
fn open_permission_for(s: &SessionState, call_id: &str) -> bool {
    s.conversation.blocks.iter().any(
        |b| matches!(&b.kind, BlockKind::Permission(p) if p.is_open() && p.tool_call_id == call_id),
    )
}

/// Settles the tools a permission request held, when the server sends no `tool.post_call` for
/// them: a denied call is `Denied`; on a cancel or an expiry it and the calls behind it (still
/// planned in the same turn) are `Interrupted`. An allowed call runs and reports itself.
fn settle_held_tools(s: &mut SessionState, call_id: &str, resolution: &str) {
    let ids: Vec<String> = match resolution {
        "deny" | "reject" => vec![call_id.to_string()],
        "cancelled" | "expired" => s
            .conversation
            .tools_by_turn
            .values()
            .find(|ids| ids.iter().any(|id| id == call_id))
            .cloned()
            .unwrap_or_default(),
        _ => return,
    };
    for id in ids {
        let bid = format!("tool:{id}");
        if let Some(b) = s.conversation.blocks.iter_mut().find(|b| b.id == bid) {
            set_tool_status_if_pending(
                b,
                if matches!(resolution, "deny" | "reject") {
                    ToolStatus::Denied
                } else {
                    ToolStatus::Interrupted
                },
            );
        }
    }
}

/// Creates or updates `tool:<id>`, owned by `(actor, turn)`; absent patch fields keep their value.
fn tool_merge(s: &mut SessionState, actor: &str, turn: &str, id: String, p: ToolPatch) {
    if !s
        .conversation
        .tools_by_turn
        .values()
        .any(|ids| ids.contains(&id))
    {
        s.conversation
            .tools_by_turn
            .entry((actor.to_string(), turn.to_string()))
            .or_default()
            .push(id.clone());
    }
    let bid = format!("tool:{id}");
    if let Some(Block {
        kind:
            BlockKind::ToolCall {
                name,
                args,
                status,
                output,
                metadata,
                duration_ms,
                exit_code,
                ..
            },
        ..
    }) = s.conversation.blocks.iter_mut().find(|b| b.id == bid)
    {
        if let Some(n) = p.name {
            *name = n;
        }
        if let Some(a) = p.args {
            *args = a;
        }
        if p.status.is_some() {
            *status = p.status;
        }
        if let Some(o) = p.output {
            *output = o;
        }
        if let Some(m) = p.metadata {
            *metadata = m;
        }
        if p.duration_ms.is_some() {
            *duration_ms = p.duration_ms;
        }
        if p.exit_code.is_some() {
            *exit_code = p.exit_code;
        }
        return;
    }
    s.conversation.blocks.push(block(
        bid,
        BlockKind::ToolCall {
            id,
            name: p.name.unwrap_or_else(|| "tool".into()),
            args: p.args.unwrap_or(Value::Null),
            status: p.status,
            output: p.output.unwrap_or_default(),
            metadata: p.metadata.unwrap_or(Value::Null),
            duration_ms: p.duration_ms,
            exit_code: p.exit_code,
        },
    ));
}

/// The details of a secret `agent.yield`, cleaned of control characters; `None` when malformed.
fn secret_request(details: &Value) -> Option<withnav_client_api::secrets::SecretRequestDetails> {
    let mut request: withnav_client_api::secrets::SecretRequestDetails =
        serde_json::from_value(details.clone()).ok()?;
    if !withnav_client_api::secrets::valid_secret_name(&request.name) {
        return None;
    }
    request.label = strip_controls(&request.label);
    request.reason = strip_controls(&request.reason);
    Some(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use ulid::Ulid;

    fn apply(state: &mut SessionState, envelope: EventEnvelope) -> Result<(), ProtocolError> {
        let mut mcp = None;
        apply_envelope(
            state,
            envelope,
            EnvelopeContext {
                own_session: None,
                read_only: false,
                default_agent: None,
                catalog: &[],
                mcp: &mut mcp,
            },
        )
    }

    #[test]
    fn parent_budget_notice_projects_without_a_child_subscription() {
        let mut state = SessionState::default();
        let session = Ulid::generate();
        let child = Ulid::generate();
        apply(
            &mut state,
            EventEnvelope::new(
                session,
                1,
                EventKind::SubagentWatchdog,
                json!({"child_session_id":child,"agent":"vigie","verdict":"budget"}),
            ),
        )
        .unwrap();
        assert_eq!(state.children[0].status, ChildStatus::OutOfSteps);
    }

    #[test]
    fn turn_boundaries_discard_unfinished_tool_arguments() {
        for (kind, payload) in [
            (EventKind::TurnStart, json!({"turn_id":"next"})),
            (EventKind::TurnEnd, json!({"outcome":"interrupted"})),
            (EventKind::TurnEnd, json!({"outcome":"error"})),
            (EventKind::SessionEnd, json!({})),
        ] {
            let mut state = SessionState::default();
            state
                .conversation
                .pending_tool_fragments
                .insert("0".into(), "unfinished".into());
            apply(
                &mut state,
                EventEnvelope::new(Ulid::generate(), 1, kind, payload),
            )
            .unwrap();
            assert!(state.conversation.pending_tool_fragments.is_empty());
        }
    }

    fn permission_envelope(seq: u64, request_id: &str, call_id: &str) -> EventEnvelope {
        EventEnvelope::new(
            Ulid::generate(),
            seq,
            EventKind::PermissionRequested,
            json!({
                "request_id": request_id,
                "tool_call_id": call_id,
                "tool": "bash",
                "arguments": "{\"command\":\"ls\"}",
                "scope": {"kind": "folder", "value": "/w"},
                "agent": "build",
                "reason": "r",
            }),
        )
    }

    fn end_envelope(seq: u64) -> EventEnvelope {
        EventEnvelope::new(Ulid::generate(), seq, EventKind::SessionEnd, json!({}))
    }

    #[test]
    fn session_end_cancels_only_prompts_still_open() {
        let mut state = SessionState::default();
        apply(&mut state, permission_envelope(1, "r-open", "c-open")).unwrap();
        apply(&mut state, permission_envelope(2, "r-done", "c-done")).unwrap();
        apply(
            &mut state,
            EventEnvelope::new(
                Ulid::generate(),
                3,
                EventKind::PermissionResolved,
                json!({"request_id":"r-done","tool_call_id":"c-done","resolution":"deny"}),
            ),
        )
        .unwrap();
        // The server said this request was no longer waiting (409) before any
        // resolution arrived: how it ended stays unknown, not cancelled.
        apply(&mut state, permission_envelope(4, "r-stale", "c-stale")).unwrap();
        if let Some(b) = state
            .conversation
            .blocks
            .iter_mut()
            .find(|b| b.id == "permission:r-stale")
            && let BlockKind::Permission(p) = &mut b.kind
        {
            p.stale = true;
        }
        // An answer was sent for the open prompt: the end forgets it, like
        // the resolution event does.
        state.answered_permission = Some("r-open".into());

        apply(&mut state, end_envelope(5)).unwrap();

        let resolutions: Vec<(String, Option<String>, bool)> = state
            .conversation
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                BlockKind::Permission(p) => {
                    Some((p.request_id.clone(), p.resolution.clone(), p.stale))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            resolutions,
            vec![
                ("r-open".into(), Some("cancelled".into()), false),
                ("r-done".into(), Some("deny".into()), false),
                ("r-stale".into(), None, true),
            ]
        );
        assert_eq!(state.answered_permission, None);
        assert!(
            state.conversation.open_permissions.is_empty()
                || state
                    .conversation
                    .open_permissions
                    .iter()
                    .all(|id| id == "permission:r-stale")
        );
    }

    fn bound_permission_envelope(seq: u64, request_id: &str) -> EventEnvelope {
        let mut envelope = permission_envelope(seq, request_id, "c1");
        envelope.payload["call_digest"] = json!("digest-1");
        envelope.payload["turn_id"] = json!("turn-1");
        envelope
    }

    fn review_envelope(seq: u64, request_id: &str, payload: serde_json::Value) -> EventEnvelope {
        let mut body = json!({"request_id": request_id, "tool_call_id": "c1"});
        for (key, value) in payload.as_object().unwrap() {
            body[key] = value.clone();
        }
        EventEnvelope::new(Ulid::generate(), seq, EventKind::PermissionReview, body)
    }

    fn resolved_envelope(seq: u64, payload: serde_json::Value) -> EventEnvelope {
        let mut body = json!({"request_id": "r1", "tool_call_id": "c1"});
        for (key, value) in payload.as_object().unwrap() {
            body[key] = value.clone();
        }
        EventEnvelope::new(Ulid::generate(), seq, EventKind::PermissionResolved, body)
    }

    fn prompt<'a>(state: &'a SessionState, request_id: &str) -> &'a PermissionPrompt {
        state
            .conversation
            .blocks
            .iter()
            .find_map(|b| match &b.kind {
                BlockKind::Permission(p) if p.request_id == request_id => Some(p),
                _ => None,
            })
            .expect("the prompt")
    }

    #[test]
    fn a_request_keeps_the_digest_and_turn_its_answer_is_bound_to() {
        let mut state = SessionState::default();
        apply(&mut state, bound_permission_envelope(1, "r1")).unwrap();
        let p = prompt(&state, "r1");
        assert_eq!(p.call_digest.as_deref(), Some("digest-1"));
        assert_eq!(p.turn_id.as_deref(), Some("turn-1"));
        assert_eq!(p.review, None);
        assert!(!p.can_hold());
    }

    #[test]
    fn the_review_follows_its_state_and_keeps_its_texts() {
        let mut state = SessionState::default();
        apply(&mut state, bound_permission_envelope(1, "r1")).unwrap();
        apply(
            &mut state,
            review_envelope(2, "r1", json!({"state": "reviewing"})),
        )
        .unwrap();
        assert!(prompt(&state, "r1").can_hold());
        apply(
            &mut state,
            review_envelope(
                3,
                "r1",
                json!({"state": "wait", "conclusion": "Deletes files\u{1b}[31m", "basis": "fix warnings", "consequence": "3 files lost"}),
            ),
        )
        .unwrap();
        let p = prompt(&state, "r1");
        assert_eq!(
            p.review,
            Some(PermissionReview {
                state: ReviewState::Wait,
                conclusion: Some("Deletes files".into()),
                basis: Some("fix warnings".into()),
                consequence: Some("3 files lost".into()),
            })
        );
        assert!(!p.can_hold(), "a finished review has nothing left to hold");
        assert!(p.is_open());
        apply(
            &mut state,
            review_envelope(4, "r1", json!({"state": "held"})),
        )
        .unwrap();
        assert_eq!(
            prompt(&state, "r1").review.as_ref().unwrap().state,
            ReviewState::Held
        );
    }

    #[test]
    fn a_review_of_an_unknown_or_ended_request_changes_nothing() {
        let mut state = SessionState::default();
        apply(&mut state, bound_permission_envelope(1, "r1")).unwrap();
        apply(
            &mut state,
            review_envelope(2, "other", json!({"state": "reviewing"})),
        )
        .unwrap();
        apply(
            &mut state,
            resolved_envelope(
                3,
                json!({"resolution": "allow_once", "approved_by": "captain"}),
            ),
        )
        .unwrap();
        apply(
            &mut state,
            review_envelope(4, "r1", json!({"state": "reviewing"})),
        )
        .unwrap();
        assert_eq!(prompt(&state, "r1").review, None);
        // A state the client does not know is ignored rather than failing the stream.
        let mut state = SessionState::default();
        apply(&mut state, bound_permission_envelope(1, "r1")).unwrap();
        apply(
            &mut state,
            review_envelope(2, "r1", json!({"state": "sleeping"})),
        )
        .unwrap();
        assert_eq!(prompt(&state, "r1").review, None);
    }

    #[test]
    fn a_call_allowed_by_metacognition_carries_its_review() {
        let mut state = SessionState::default();
        apply(&mut state, bound_permission_envelope(1, "r1")).unwrap();
        apply(
            &mut state,
            review_envelope(2, "r1", json!({"state": "reviewing"})),
        )
        .unwrap();
        apply(
            &mut state,
            resolved_envelope(
                3,
                json!({"resolution": "allow_once", "approved_by": "metacognition",
                    "review": {"conclusion": "Release implies the push", "basis": "release 0.8.4", "consequence": "pushes the tag"}}),
            ),
        )
        .unwrap();
        let p = prompt(&state, "r1");
        assert_eq!(p.resolution.as_deref(), Some("allow_once"));
        assert_eq!(p.approved_by.as_deref(), Some("metacognition"));
        assert_eq!(
            p.review,
            Some(PermissionReview {
                state: ReviewState::Allowed,
                conclusion: Some("Release implies the push".into()),
                basis: Some("release 0.8.4".into()),
                consequence: Some("pushes the tag".into()),
            })
        );
        assert!(!p.review_cancelled);
    }

    #[test]
    fn the_review_is_cancelled_only_when_the_captain_answers_while_it_runs() {
        let answered = |review: Option<serde_json::Value>, resolved: serde_json::Value| {
            let mut state = SessionState::default();
            apply(&mut state, bound_permission_envelope(1, "r1")).unwrap();
            if let Some(review) = review {
                apply(&mut state, review_envelope(2, "r1", review)).unwrap();
            }
            apply(&mut state, resolved_envelope(3, resolved)).unwrap();
            prompt(&state, "r1").clone()
        };
        let captain = json!({"resolution": "allow_once", "approved_by": "captain"});
        assert!(answered(Some(json!({"state": "reviewing"})), captain.clone()).review_cancelled);
        assert!(
            !answered(
                Some(json!({"state": "wait", "conclusion": "c"})),
                captain.clone()
            )
            .review_cancelled
        );
        assert!(!answered(Some(json!({"state": "held"})), captain.clone()).review_cancelled);
        assert!(!answered(None, captain).review_cancelled);
        // A stopped turn is not an answer.
        assert!(
            !answered(
                Some(json!({"state": "reviewing"})),
                json!({"resolution": "cancelled"})
            )
            .review_cancelled
        );
    }

    #[test]
    fn session_end_keeps_a_turn_already_interrupted_by_its_own_event() {
        let session = Ulid::generate();
        let mut state = SessionState::default();
        apply(
            &mut state,
            EventEnvelope::new(session, 1, EventKind::TurnStart, json!({"turn_id":"t1"})),
        )
        .unwrap();
        apply(
            &mut state,
            EventEnvelope::new(
                session,
                2,
                EventKind::ToolPreCall,
                json!({"tool_call_id":"c1","name":"bash","args":{"command":"sleep 1"}}),
            ),
        )
        .unwrap();
        apply(
            &mut state,
            EventEnvelope::new(
                session,
                3,
                EventKind::TurnEnd,
                json!({"turn_id":"t1","outcome":"interrupted"}),
            ),
        )
        .unwrap();
        // The turn's own event already settled its running call: the status
        // is interrupted BEFORE the session ends, and the end adds nothing.
        let status = state
            .conversation
            .blocks
            .iter()
            .find_map(|b| match &b.kind {
                BlockKind::ToolCall { id, status, .. } if id == "c1" => *status,
                _ => None,
            });
        assert_eq!(status, Some(ToolStatus::Interrupted));
        let notices = state
            .conversation
            .blocks
            .iter()
            .filter(|b| matches!(&b.kind, BlockKind::Notice(text) if text == "turn interrupted"))
            .count();
        assert_eq!(notices, 1);
        let before = state.conversation.blocks.len();

        apply(&mut state, end_envelope(4)).unwrap();

        let status = state
            .conversation
            .blocks
            .iter()
            .find_map(|b| match &b.kind {
                BlockKind::ToolCall { id, status, .. } if id == "c1" => *status,
                _ => None,
            });
        assert_eq!(status, Some(ToolStatus::Interrupted));
        let notices = state
            .conversation
            .blocks
            .iter()
            .filter(|b| matches!(&b.kind, BlockKind::Notice(text) if text == "turn interrupted"))
            .count();
        assert_eq!(notices, 1, "the end adds no second interruption notice");
        assert_eq!(state.conversation.blocks.len(), before);
        assert_eq!(state.conversation.current_turn, None);
    }

    #[test]
    fn budget_yield_stays_out_of_steps_through_turn_end_and_agent_state() {
        for kind in [Some("budget"), Some("choice"), None] {
            let mut state = SessionState::default();
            let session = Ulid::generate();
            for (seq, event, payload) in [
                (
                    1,
                    EventKind::AgentYield,
                    json!({"question":"step budget exhausted", "kind":kind,
                        "details":{"limit":500}}),
                ),
                (2, EventKind::TurnEnd, json!({"outcome":"yielded"})),
                (3, EventKind::AgentState, json!({"to":"yielded"})),
            ] {
                apply(&mut state, EventEnvelope::new(session, seq, event, payload)).unwrap();
                assert_eq!(
                    state.activity,
                    if kind == Some("budget") {
                        Activity::OutOfSteps
                    } else {
                        Activity::AwaitingUser
                    }
                );
            }
            assert_eq!(
                state.conversation.blocks[0].kind,
                if kind == Some("budget") {
                    BlockKind::Notice(
                        "Out of steps (limit: 500) · send a message to continue".into(),
                    )
                } else {
                    BlockKind::YieldQuestion("step budget exhausted".into())
                }
            );
        }
    }
}
