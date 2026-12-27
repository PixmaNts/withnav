//! A workflow or a source version, as `workflow_propose`, `source_propose`, a return to an
//! earlier version or a model replacement proposes it. The engine keeps it, checks it and accepts
//! it itself: what the owner reads is read again each time, against the home as it is.

use assistant_api::web::{Diagnostic, ProposalItem};
use assistant_engine::Offered;

use super::{Change, Content, Sheet};
use crate::persona_host::HostCore;

/// What stands for the content of the engine's own proposal `item`.
pub(super) fn content(item: &ProposalItem) -> Content {
    let mut sheet = Sheet::accepted_by("Activer");
    // A source has no page of its own: the workflows' page lists them.
    sheet.link = Some(match &item.target {
        Some(id) if item.kind == "workflow" => format!("#workflows/{id}"),
        _ => "#workflows".to_owned(),
    });
    Content {
        sheet,
        change: Change::Definition(item.id.clone()),
    }
}

/// Adds what proposal `id` offers to `sheet`, and says why it can no longer be accepted.
pub(super) fn show(host: &HostCore, id: &str, sheet: &mut Sheet) -> Option<String> {
    match host.engine.proposed_definition(id) {
        Ok(Some(Offered { change, problems })) => {
            sheet.definition = Some(change);
            why(&problems)
        }
        Ok(None) => Some("ce qui était proposé n’est plus là".to_owned()),
        Err(error) => Some(error.to_string()),
    }
}

/// Accepts proposal `id` as `sheet` showed it.
pub(super) async fn apply(host: &HostCore, id: &str, sheet: &Sheet) -> Result<(), String> {
    let restores = sheet
        .definition
        .as_ref()
        .map(|definition| definition.withdrawn_rights.clone())
        .unwrap_or_default();
    match host.engine.accept_definition(id, restores).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(problems)) => Err(why(&problems).unwrap_or_default()),
        Err(error) => Err(error.to_string()),
    }
}

/// The first problem, in the owner's words.
fn why(problems: &[Diagnostic]) -> Option<String> {
    let problem = problems.first()?;
    let words = match problem.code.as_str() {
        "stale_base" => "la version en service a changé depuis qu’il a été proposé",
        "instant_passed" => "l’heure prévue est passée",
        "unavailable_tool" => "un outil qu’il appelle n’est plus disponible",
        "unavailable_model" => "un modèle qu’il appelle n’est plus disponible",
        "unknown_persona" | "unknown_callable_persona" | "unavailable_persona" => {
            "un persona qu’il nomme n’est plus servi"
        }
        "unknown_task" | "task_not_todo" | "task_revision_changed" => {
            "la tâche qu’il attend a changé"
        }
        "event_kind_schema_mismatch" => {
            "cette source a déjà d’autres champs installés, que des workflows lisent"
        }
        _ => return Some(format!("elle n’est plus valide ({})", problem.message)),
    };
    Some(words.to_owned())
}
