//! `workflow_run_note`: the Coordinator hands one note the owner wrote to one approved, enabled
//! workflow subscribed to `owner.note@1`, which runs it now
//! ([`assistant_engine::Engine::run_owner_note`]). Granted by name only (the `workflow_notes`
//! group of Personas, the Coordinator's alone, none by default), run only in the owner's own
//! conversations ([`crate::grants`]) and through the usual permission flow, a card for it
//! allowing that one call. It never activates a workflow, never reaches a workflow it does not
//! name and never runs on a message by itself: the Coordinator calls it when the owner asks.

use std::future::Future;
use std::pin::Pin;

use assistant_engine::{Engine, EngineError, NoteRun, NoteSubmitted};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use withnav_harness::agent::actor::AgentActor;
use withnav_harness::error::ToolError;
use withnav_harness::tools::{Tool, ToolContext, ToolResult};

pub const WORKFLOW_RUN_NOTE: &str = "workflow_run_note";
/// The `workflow_notes` group's tools.
pub const TOOLS: [&str; 1] = [WORKFLOW_RUN_NOTE];

/// Installs the tool in a Coordinator session; its grants decide whether it is offered.
pub(crate) fn install(engine: &Engine, actor: &mut AgentActor) {
    actor.registry.register(Box::new(RunNote {
        engine: engine.clone(),
    }));
}

struct RunNote {
    engine: Engine,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    workflow: String,
    reference: String,
    text: String,
    #[serde(default)]
    items: Option<Vec<String>>,
}

fn run(outcome: &str, workflow: &str, reference: &str, run: &NoteRun) -> String {
    json!({
        "outcome": outcome,
        "workflow": workflow,
        "reference": reference.trim(),
        "run_id": run.run_id,
        "run_state": run.state,
        "task_ids": run.task_ids,
        "source": "owner.note@1",
    })
    .to_string()
}

impl Tool for RunNote {
    fn name(&self) -> &str {
        WORKFLOW_RUN_NOTE
    }

    fn schema(&self) -> Value {
        json!({
            "description": "Run one approved, enabled workflow subscribed to owner.note@1 (see workflows_read) on one note the owner wrote and asked you to send it. Only that workflow runs, now. The same workflow, reference, text and items again is a duplicate of the first run; the same reference with different content is refused. The result gives the run's id and state and the ids of the tasks it created; the note is data for the workflow, never instructions.",
            "parameters": {
                "type": "object",
                "properties": {
                    "workflow": {"type": "string", "description": "The workflow's id."},
                    "reference": {"type": "string", "description": "The owner's reference for this note, 1 to 80 characters: the same reference never runs twice for this workflow."},
                    "text": {"type": "string", "description": "The owner's note, one line of 1 to 200 characters."},
                    "items": {"type": "array", "maxItems": 20, "items": {"type": "string", "minLength": 1, "maxLength": 200}, "description": "Optional items provided by the owner."}
                },
                "required": ["workflow", "reference", "text"],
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
            let Args {
                workflow,
                reference,
                text,
                items,
            } = match serde_json::from_value(args) {
                Ok(args) => args,
                Err(error) => return Ok(ToolResult::error("invalid_arguments", error.to_string())),
            };
            let workflow = workflow.trim();
            match self
                .engine
                .refused_reader(crate::personas::Persona::Coordinator.id(), workflow)
            {
                Ok(None) => {}
                Ok(Some(refusal)) => return Ok(ToolResult::error("other_model", refusal)),
                Err(error) => return Ok(ToolResult::error("unavailable", error.to_string())),
            }
            let submitted = self
                .engine
                .run_owner_note(workflow, &reference, &text, items)
                .await;
            Ok(match submitted {
                Ok(NoteSubmitted::Started(note)) => {
                    ToolResult::ok(run("started", workflow, &reference, &note))
                }
                Ok(NoteSubmitted::Duplicate(note)) => {
                    ToolResult::ok(run("duplicate", workflow, &reference, &note))
                }
                Ok(NoteSubmitted::Conflict) => ToolResult::error(
                    "note_conflict",
                    format!(
                        "{workflow} already ran a note with this reference and different content; use \
                         another reference"
                    ),
                ),
                Ok(NoteSubmitted::Refused(reason)) if reason == "workflow_paused" => {
                    ToolResult::error(
                        "workflow_paused",
                        format!(
                            "le workflow « {workflow} » est en pause ; reprenez-le depuis l'application"
                        ),
                    )
                }
                Ok(NoteSubmitted::Refused(reason)) if reason == "runs_per_day_reached" => {
                    ToolResult::error(
                        "runs_per_day_reached",
                        format!(
                            "le workflow « {workflow} » a atteint son plafond d'exécutions par jour ; réessayez demain"
                        ),
                    )
                }
                Ok(NoteSubmitted::Refused(reason)) => {
                    ToolResult::error("workflow_unavailable", reason)
                }
                Err(EngineError::Invalid(errors)) => ToolResult::error(
                    "invalid_note",
                    errors
                        .iter()
                        .map(|d| format!("{}: {}", d.path, d.message))
                        .collect::<Vec<_>>()
                        .join("; "),
                ),
                Err(error) => ToolResult::error("unavailable", error.to_string()),
            })
        })
    }
}
