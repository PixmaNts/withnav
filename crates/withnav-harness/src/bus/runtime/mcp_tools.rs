//! Refreshing a session's MCP tools between two turns. The registry is what the model is
//! offered and what dispatch runs, so it only changes while nothing runs: a turn, a held
//! `ask` and a held permission request all keep the tools they started with.

use std::sync::Arc;

use serde_json::json;
use ulid::Ulid;

use crate::agent::actor::AgentActor;
use crate::bus::event::EventKind;
use crate::bus::sequencer::{Candidate, Sequencer};
use crate::mcp::{InstalledTools, McpManager, ToolChange};
use crate::provider::openai::{ChatMessage, UserProvenance};
use crate::tools::Tool;

/// Names listed in one note; the rest are counted.
const NOTE_NAMES: usize = 20;

/// Asks the runtime to reconcile a session's tools with the servers' current inventory.
/// The inventory is read when the refresh runs, not when it is asked, so a request that
/// waited for a turn never installs an older list.
pub struct McpRefresh {
    pub manager: Arc<McpManager>,
    pub installed: InstalledTools,
}

impl std::fmt::Debug for McpRefresh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("McpRefresh")
    }
}

/// Installs the servers' current tools into the actor's registry and tells the Captain what
/// was added or removed. The role's own tool policy still filters on top of the registry.
/// The new offer is recorded in `status` before the note is published, so a reader of the note
/// sees the tools it announces.
pub(super) fn apply(
    actor: &mut AgentActor,
    status: &super::RuntimeStatus,
    sequencer: &Sequencer,
    request: McpRefresh,
) {
    // The host replaced servers or composition: the next message installs both together. What
    // is retired is let go now, so its connection closes while the session is idle.
    if status.composition_stale() {
        let retired: std::collections::HashSet<String> =
            request.installed.release_retired().into_iter().collect();
        actor.registry.retain(|name| !retired.contains(name));
        return;
    }
    let Some(change) = request.installed.refresh(request.manager.inventory()) else {
        return;
    };
    let ToolChange {
        tools,
        added,
        removed,
        updated,
        warnings,
    } = &change;
    let before = status.offered();
    // A removed or updated tool leaves the registry first, so a name a server dropped can no
    // longer be dispatched.
    let leaving: std::collections::HashSet<&str> =
        removed.iter().chain(updated).map(String::as_str).collect();
    actor.registry.retain(|name| !leaving.contains(name));
    for tool in tools.iter() {
        if added.iter().chain(updated).any(|wire| wire == tool.name())
            && actor.host.permits(tool.name())
        {
            actor.registry.register(Box::new(tool.clone()));
        }
    }
    tell(actor, status, sequencer, "mcp_tools", &before, warnings);
}

/// What a session offered its model at one moment.
pub(crate) struct Offered {
    pub names: Vec<String>,
    pub inputs: std::collections::HashMap<String, serde_json::Value>,
}

/// Records what `actor` offers now and tells what changed since `before`: the conversation by a
/// `command.result` named `event`, and, where the host asks for it, a model that has already
/// answered by a note ahead of its next answer.
pub(crate) fn tell(
    actor: &mut AgentActor,
    status: &super::RuntimeStatus,
    sequencer: &Sequencer,
    event: &str,
    before: &Offered,
    warnings: &[String],
) {
    status.record_offer(actor);
    let after = status.offered();
    let only = |names: &[String], others: &[String]| -> Vec<String> {
        let mut found: Vec<_> = names
            .iter()
            .filter(|name| !others.contains(name))
            .cloned()
            .collect();
        found.sort();
        found
    };
    let added = only(&after.names, &before.names);
    let removed = only(&before.names, &after.names);
    let mut changed: Vec<String> = after
        .inputs
        .iter()
        .filter(|(name, inputs)| before.inputs.get(*name).is_some_and(|was| was != *inputs))
        .map(|(name, _)| name.clone())
        .collect();
    changed.sort();
    let tools = [("added", added), ("removed", removed), ("changed", changed)];
    let answered = actor
        .transcript
        .iter()
        .any(|message| matches!(message, ChatMessage::Assistant { .. }));
    if actor.host.tool_change_note && answered && tools.iter().any(|(_, names)| !names.is_empty()) {
        actor.transcript.push(ChatMessage::User {
            provenance: UserProvenance::Navigator,
            content: format!(
                "Note from the host, not from the user: the tools of this conversation changed. {}",
                json!({ "tools_changed": note(&tools) })
            ),
            images: Vec::new(),
        });
    }
    let mut data = note(&tools);
    if let Some(warned) = note(&[("warnings", warnings.to_vec())]).as_object()
        && let Some(data) = data.as_object_mut()
    {
        data.extend(warned.clone());
    }
    if data.as_object().is_some_and(|data| !data.is_empty()) {
        let _ = sequencer.publish(Candidate::new(
            EventKind::CommandResult,
            json!({
                "operation_id": Ulid::generate(),
                "name": event,
                "ok": true,
                "data": crate::bus::event::CommandResult::bound_data(data),
            }),
        ));
    }
}

/// The non-empty lists of names, each cut at [`NOTE_NAMES`] with the count of the rest.
fn note(lists: &[(&str, Vec<String>)]) -> serde_json::Value {
    let mut data = serde_json::Map::new();
    for (key, names) in lists {
        if names.is_empty() {
            continue;
        }
        data.insert((*key).into(), json!(&names[..names.len().min(NOTE_NAMES)]));
        if names.len() > NOTE_NAMES {
            data.insert(format!("{key}_more"), json!(names.len() - NOTE_NAMES));
        }
    }
    serde_json::Value::Object(data)
}
