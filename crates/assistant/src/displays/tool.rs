//! The two tools of the `displays` group. `display` draws an answer in blocks in the owner's
//! conversation: Bosco reads it strictly, takes the figures of the reads it names itself, and says
//! which are its own and which the model's. `display_keep` prepares the box in which the owner
//! keeps an answer he asked to keep; it keeps nothing.
//!
//! Neither reaches anything outside the conversation, so no question precedes them: installing
//! Bosco is the owner's approval ([`allow`]), as for the skills it ships.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};

use assistant_api::display::Answer;
use assistant_api::web::{Diagnostic, RhythmRequest};
use assistant_core::display::{copied, schema_with_reads};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::agent::actor::AgentActor;
use withnav_harness::error::ToolError;
use withnav_harness::permission::rules::{Effect, RuleFilter, RuleOrigin, RuleScope};
use withnav_harness::permission::store::PermissionStore;
use withnav_harness::session::StartedSession;
use withnav_harness::tools::{Tool, ToolContext, ToolResult};

use super::{Answered, Turn};
use crate::introspection::HostCell;
use crate::personas::Persona;

pub const DISPLAY: &str = "display";
pub const DISPLAY_KEEP: &str = "display_keep";
/// The `displays` group's tools.
pub const TOOLS: [&str; 2] = [DISPLAY, DISPLAY_KEEP];

const DRAW: &str = "Draw your answer for the owner in the conversation: a chart, a table, a list, a drawing. Draw, without being asked, when the answer compares things, follows something in time, or holds more than three figures; never write a Markdown table. A plain sentence is enough for one fact, a yes or no, or an opinion. Read first: a block takes its figures from what you read for this request with `from`, and Bosco then vouches for them; figures you write yourself are marked as yours. Labels, column and series names say what is measured, never what you think of it. Nothing in it can be pressed. Then end with one or two sentences saying what to conclude, without repeating the figures. A refusal lists every fault with its place: correct them all and draw again.";
const KEEP: &str = "Prepare the box in which the owner keeps an answer you drew in this conversation, when he asks to keep it (« garde ça », « remets-moi ça tous les matins »). Call it only on his own words. It keeps nothing: he chooses and confirms in the box, which Bosco fills with what fits. Give only what he said: where (`today` for Aujourd’hui, `page` for a page of its own), a name, and when he wants the question asked again. Then tell him in one sentence to check the box.";

/// Installs both in a session of `persona`; its grants decide whether they are offered.
pub(crate) fn install(
    host: &HostCell,
    persona: &Persona,
    session: &StartedSession,
    actor: &mut AgentActor,
) {
    for name in TOOLS {
        actor.registry.register(Box::new(DisplayTool {
            name,
            persona: persona.clone(),
            place: Place::Conversation {
                host: Arc::clone(host),
                id: session.id.to_string(),
            },
        }));
    }
}

/// Lets both run without a question, once: a rule the owner withdrew in Administration stays
/// withdrawn, and each drawing asks him then.
pub(crate) fn allow(data_dir: &std::path::Path) -> Result<(), String> {
    const ANY: &str = "display*";
    let store = PermissionStore::open(data_dir).map_err(|error| error.to_string())?;
    let rules = store
        .list(&RuleFilter {
            include_revoked: true,
            ..RuleFilter::default()
        })
        .map_err(|error| error.to_string())?;
    if rules.iter().any(|rule| rule.action == ANY) {
        return Ok(());
    }
    store
        .add(
            ANY,
            "*",
            Effect::Allow,
            RuleScope::Global,
            RuleOrigin::Manual,
        )
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Where a display is drawn, and so what it may take its figures from.
enum Place {
    Conversation {
        host: HostCell,
        id: String,
    },
    /// A question asked again: the reads are made already, and the answer goes to `drawn`.
    Again {
        reads: Vec<Answered>,
        model: String,
        drawn: Arc<Mutex<Option<Answer>>>,
    },
}

struct DisplayTool {
    name: &'static str,
    persona: Persona,
    place: Place,
}

/// The `display` of a question asked again: `reads` are its answers, and the last display drawn
/// is left in `drawn`.
pub(super) fn again(
    persona: &Persona,
    model: String,
    reads: Vec<Answered>,
    drawn: Arc<Mutex<Option<Answer>>>,
) -> Box<dyn Tool> {
    Box::new(DisplayTool {
        name: DISPLAY,
        persona: persona.clone(),
        place: Place::Again {
            reads,
            model,
            drawn,
        },
    })
}

/// `display_keep`'s arguments.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct KeepArgs {
    #[serde(default)]
    place: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    every: Option<String>,
    #[serde(default)]
    at: Option<String>,
    #[serde(default)]
    day: Option<String>,
}

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .replace_nanosecond(0)
        .ok()
        .and_then(|now| {
            now.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .unwrap_or_default()
}

/// The most faults told at once.
const FAULTS: usize = 20;

fn faults(problems: &[Diagnostic]) -> ToolResult {
    let lines: Vec<String> = problems
        .iter()
        .take(FAULTS)
        .map(|problem| format!("- {}: {}", problem.path, problem.message))
        .collect();
    ToolResult::error(
        "invalid_display",
        format!(
            "nothing was drawn; correct every fault and draw again:\n{}",
            lines.join("\n")
        ),
    )
}

impl Tool for DisplayTool {
    fn name(&self) -> &str {
        self.name
    }

    fn schema(&self) -> Value {
        if self.name == DISPLAY {
            return json!({"description": DRAW, "parameters": schema_with_reads()});
        }
        json!({
            "description": KEEP,
            "parameters": {
                "type": "object",
                "properties": {
                    "place": {"type": "string", "enum": ["today", "page"]},
                    "name": {"type": "string", "maxLength": 120},
                    "every": {"type": "string", "enum": ["hour", "day", "week"], "description": "Only when he wants the question asked again regularly."},
                    "at": {"type": "string", "description": "HH:MM on his clock, with day or week."},
                    "day": {"type": "string", "enum": super::DAYS, "description": "With week."}
                },
                "additionalProperties": false
            }
        })
    }

    fn call<'a>(
        &'a self,
        args: Value,
        cancel: CancellationToken,
        _cx: &'a ToolContext,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult, ToolError>> + Send + 'a>> {
        Box::pin(async move {
            if cancel.is_cancelled() {
                return Err(ToolError::Canceled);
            }
            Ok(if self.name == DISPLAY {
                self.draw(args).await
            } else {
                self.keep(args).await
            })
        })
    }
}

impl DisplayTool {
    /// What was read for this request, and the model answering it.
    async fn read_so_far(&self) -> Result<(Vec<Answered>, String), Box<ToolResult>> {
        let (host, id) = match &self.place {
            Place::Again { reads, model, .. } => return Ok((reads.clone(), model.clone())),
            Place::Conversation { host, id } => (host, id),
        };
        let gone = || {
            Box::new(ToolResult::error(
                "unavailable",
                "the conversation could not be read: try again",
            ))
        };
        let core = host.get().and_then(Weak::upgrade).ok_or_else(gone)?;
        let service = core.services.get(&self.persona).ok_or_else(gone)?;
        let events = super::events(service, id).await.ok_or_else(gone)?;
        let session = id.parse().map_err(|_| gone())?;
        let model = service
            .session_summary(session)
            .await
            .map(|summary| summary.model)
            .unwrap_or_default();
        Ok((Turn::of(&events, None).reads(), model))
    }

    async fn draw(&self, authored: Value) -> ToolResult {
        let (answered, model) = match self.read_so_far().await {
            Ok(read) => read,
            Err(refusal) => return *refusal,
        };
        let mut problems = pictures(&authored);
        let outside: Vec<(&str, String)> = answered
            .iter()
            .filter_map(|read| Some((read.call.tool.as_str(), outside(read)?)))
            .collect();
        let outside: Vec<(&str, &str)> = outside
            .iter()
            .map(|(tool, text)| (*tool, text.as_str()))
            .collect();
        problems.extend(copied(&authored, &outside));
        let filled = match super::read(&authored, &answered) {
            Ok(filled) if problems.is_empty() => filled,
            Ok(_) => return faults(&problems),
            Err(more) => {
                problems.extend(more);
                return faults(&problems);
            }
        };
        let answer = Answer {
            display: filled.display,
            reads: filled.reads,
            author: self.persona.id().to_owned(),
            model,
            at: now(),
        };
        let metadata = json!({ "display": answer });
        if let Place::Again { drawn, .. } = &self.place {
            *drawn
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(answer);
        }
        ToolResult::ok("Drawn: the owner sees it here, and it stays in the conversation. Say what to conclude in one or two sentences; he can keep it with « Garde ça » under it.")
            .with_metadata(metadata)
    }

    async fn keep(&self, args: Value) -> ToolResult {
        let args: KeepArgs = match serde_json::from_value(args) {
            Ok(args) => args,
            Err(error) => return ToolResult::error("invalid_arguments", error.to_string()),
        };
        let Place::Conversation { host, id } = &self.place else {
            return ToolResult::error("unavailable", "nothing is kept here");
        };
        if args
            .place
            .as_deref()
            .is_some_and(|place| !["today", "page"].contains(&place))
        {
            return ToolResult::error("invalid_arguments", "place is \"today\" or \"page\"");
        }
        let rhythm = args.every.map(|every| RhythmRequest {
            every,
            at: args.at,
            day: args.day,
        });
        if rhythm
            .as_ref()
            .is_some_and(|rhythm| super::rhythm_of(rhythm).is_none())
        {
            return ToolResult::error(
                "invalid_arguments",
                "every hour alone, every day with at (HH:MM), or every week with day and at",
            );
        }
        let events = match host.get().and_then(Weak::upgrade) {
            Some(core) => match core.services.get(&self.persona) {
                Some(service) => super::events(service, id).await,
                None => None,
            },
            None => None,
        };
        let Some(call) = events.as_deref().and_then(last_drawn) else {
            return ToolResult::error(
                "nothing_drawn",
                "no answer was drawn in this conversation: draw it with display first, then prepare the box",
            );
        };
        let mut keep = json!({ "call": call });
        for (name, value) in [
            ("place", args.place.map(Value::from)),
            ("name", args.name.map(Value::from)),
            ("rhythm", rhythm.map(|rhythm| json!(rhythm))),
        ] {
            if let Some(value) = value {
                keep[name] = value;
            }
        }
        ToolResult::ok("The box is ready under this answer. Nothing is kept until the owner confirms in it: tell him so in one sentence, and never say it is kept.")
            .with_metadata(json!({ "keep": keep }))
    }
}

/// The last answer drawn, by its call.
fn last_drawn(events: &[withnav_client_api::event::EventEnvelope]) -> Option<String> {
    let drawn = events.iter().rfind(|event| {
        event.kind == "tool.post_call" && event.payload["metadata"]["display"].is_object()
    })?;
    drawn.payload["tool_call_id"].as_str().map(str::to_owned)
}

/// No read of a conversation hands over a picture yet: a name made up would show an empty frame.
fn pictures(authored: &Value) -> Vec<Diagnostic> {
    let blocks = authored["blocks"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate();
    blocks
        .flat_map(|(block, value)| {
            let items = value["items"].as_array().into_iter().flatten().enumerate();
            items
                .filter(|(_, item)| !item["image"].is_null())
                .map(move |(item, _)| Diagnostic {
                    code: "image_unknown".into(),
                    path: format!("blocks[{block}].items[{item}].image"),
                    step_id: None,
                    message: "no picture can be shown here; give the page in url instead".into(),
                })
        })
        .collect()
}

/// The words of `read` that came from outside: an outside tool's answer whole, and what the engine
/// marked as such in its own.
fn outside(read: &Answered) -> Option<String> {
    fn quoted(value: &Value, out: &mut String) {
        match value {
            Value::Object(map) => {
                for (name, value) in map {
                    match value {
                        Value::String(text) if name == "quoted_outside_text" => {
                            out.push('\n');
                            out.push_str(text);
                        }
                        _ => quoted(value, out),
                    }
                }
            }
            Value::Array(entries) => entries.iter().for_each(|entry| quoted(entry, out)),
            _ => {}
        }
    }
    if read.call.tool.starts_with("mcp__") || read.call.tool == "fetch" {
        return Some(read.output.clone());
    }
    let mut out = String::new();
    quoted(read.data.as_ref()?, &mut out);
    (!out.is_empty()).then_some(out)
}
