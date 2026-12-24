//! The rights the owner granted beyond the personas' definitions, and taking them back (class
//! Owner for all three routes). Two kinds exist: the allow rules an "Always" answer saved in the
//! permission database, and the rights of approved workflow versions in engine.db. Both are read
//! by the next call, so a withdrawal needs no restart. Nothing here creates or widens a right:
//! deny and ask rules are restrictions, so they are neither listed nor removable.
//!
//! The assistant has no configuration file that writes permission rules.

use std::collections::HashMap;

use assistant_api::web::{
    AgentStepTools, RightsView, RuleGrantItem, WorkflowRightItem, WorkflowRightKind,
    WorkflowRightWithdrawal,
};
use assistant_core::display::exact;
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use withnav_harness::error::ServerError;
use withnav_harness::permission::rules::{Grant, RuleOrigin, RuleScope, Withdrawal};
use withnav_harness::session::Service;
use withnav_harness::tools::{canonical_path, path_key};

use super::handlers::engine_read;
use super::pause::json_object;
use super::{HostState, problem};
use crate::persona_host::HostCore;

fn unavailable() -> Response {
    problem::problem(StatusCode::SERVICE_UNAVAILABLE, "unavailable", vec![])
}

fn no_conversations() -> Response {
    problem::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "conversations_unavailable",
        vec![],
    )
}

/// The served personas a rule of `scope` reaches, and the owner's name for that scope.
fn reach(host: &HostCore, scope: &RuleScope) -> (&'static str, Option<String>, Vec<String>) {
    let (kind, folder) = match scope {
        RuleScope::Global => ("everyone", None),
        RuleScope::Project(path) => ("folder", Some(path)),
        RuleScope::Agent(_) => ("agent", None),
        RuleScope::AgentInWorkspace { workspace, .. } => ("persona_folder", Some(workspace)),
    };
    let key = |path: &std::path::Path| {
        canonical_path(path).map_or_else(|_| path_key(path), |path| path_key(&path))
    };
    let personas = host
        .services()
        .into_iter()
        .map(|(persona, _)| persona)
        .filter(|persona| {
            let inside = |folder: &std::path::Path| {
                host.files(persona)
                    .is_some_and(|files| key(files.canonical_root()) == key(folder))
            };
            match scope {
                RuleScope::Global => true,
                RuleScope::Project(path) => inside(path),
                RuleScope::Agent(agent) => agent == persona.id(),
                // A persona's sessions also run under the profile's agent id.
                RuleScope::AgentInWorkspace { agent, workspace } => {
                    (agent == persona.id() || agent == crate::profile::AGENT) && inside(workspace)
                }
            }
        })
        .map(|persona| persona.id().to_owned())
        .collect();
    (
        kind,
        folder.map(|folder| folder.display().to_string()),
        personas,
    )
}

/// The action a workflow tool right is called under, when a written rule is what lets it run: an
/// MCP tool, or the native `fetch`. The other native tools read inside the persona's folder, where
/// no rule is needed, and are refused elsewhere whatever the rules say.
fn called_action(right: &WorkflowRightItem) -> Option<String> {
    if right.kind != WorkflowRightKind::Tool {
        return None;
    }
    if right.target == "native:fetch" {
        return Some("fetch".into());
    }
    let (server, tool) = right.target.split_once('/')?;
    // An extension's tool runs by the approval alone: no written rule decides it.
    if server.starts_with(assistant_core::extension::WORKFLOW_SERVER) {
        return None;
    }
    Some(format!("mcp__{server}__{tool}"))
}

/// The actions unattended steps are called under, each with its workflow and persona: the tool
/// steps' rights in effect, and the agent steps that list `fetch`, the one native tool of an agent
/// step a written rule decides.
struct Calls(Vec<(String, String, String)>);

impl Calls {
    fn of(workflows: &[WorkflowRightItem], agents: &[AgentStepTools]) -> Self {
        let tools = workflows
            .iter()
            .filter(|right| right.withdrawn_at.is_none() && right.state == "enabled")
            .filter_map(|right| {
                Some((
                    called_action(right)?,
                    right.workflow.clone(),
                    right.persona.clone()?,
                ))
            });
        let agents = agents
            .iter()
            .filter(|step| step.state == "enabled" && step.tools.iter().any(|t| t == "fetch"))
            .filter_map(|step| {
                Some(("fetch".into(), step.workflow.clone(), step.persona.clone()?))
            });
        Self(tools.chain(agents).collect())
    }
}

fn rule_item(
    host: &HostCore,
    grant: Grant,
    calls: &Calls,
    matching: &HashMap<String, Vec<i64>>,
) -> RuleGrantItem {
    let Grant { rule, last_used_at } = grant;
    let (scope, folder, personas) = reach(host, &rule.scope);
    let affects: std::collections::BTreeSet<String> = calls
        .0
        .iter()
        .filter(|(action, _, persona)| {
            personas.contains(persona)
                && matching
                    .get(action)
                    .is_some_and(|ids| ids.contains(&rule.id))
        })
        .map(|(_, workflow, _)| workflow.clone())
        .collect();
    RuleGrantItem {
        id: rule.id,
        action: rule.action,
        pattern: rule.resource,
        scope: scope.to_owned(),
        folder,
        personas,
        origin: match rule.origin {
            RuleOrigin::Always => "always",
            RuleOrigin::Manual => "manual",
            RuleOrigin::Flow => "flow",
        }
        .to_owned(),
        created_at: rule.created_at,
        last_used_at,
        affects: affects.into_iter().collect(),
        covered_by: Vec::new(),
    }
}

/// The allow rules in effect, each with the workflows it may let run and the rules that also
/// match its action.
async fn rules(
    host: &HostCore,
    service: &Service,
    calls: &Calls,
) -> Result<Vec<RuleGrantItem>, ServerError> {
    let grants = service.permission_grants().await?;
    let actions = grants
        .iter()
        .map(|grant| grant.rule.action.clone())
        .chain(calls.0.iter().map(|(action, _, _)| action.clone()))
        .collect();
    let matching = service.permission_rules_matching(actions).await?;
    let mut items: Vec<RuleGrantItem> = grants
        .into_iter()
        .map(|grant| rule_item(host, grant, calls, &matching))
        .collect();
    let covered: Vec<Vec<i64>> = items
        .iter()
        .map(|item| {
            items
                .iter()
                .filter(|other| {
                    other.id != item.id
                        && matching
                            .get(&item.action)
                            .is_some_and(|ids| ids.contains(&other.id))
                        && other.personas.iter().any(|p| item.personas.contains(p))
                })
                .map(|other| other.id)
                .collect()
        })
        .collect();
    for (item, covered_by) in items.iter_mut().zip(covered) {
        item.covered_by = covered_by;
    }
    Ok(items)
}

/// `GET /api/v1/admin/rights`: `200` with both lists; `503 unavailable` when either cannot be
/// read, so a partial list is never taken for all there is.
pub(super) async fn view(State(state): State<HostState>) -> Response {
    let workflows = match engine_read(state.engine.clone(), |engine| engine.workflow_rights()).await
    {
        Ok(workflows) => workflows,
        // The read already logged its cause.
        Err(_) => return unavailable(),
    };
    let agent_tools =
        match engine_read(state.engine.clone(), |engine| engine.agent_step_tools()).await {
            Ok(tools) => tools,
            Err(_) => return unavailable(),
        };
    let extensions =
        match engine_read(state.engine.clone(), |engine| engine.extension_waivers()).await {
            Ok(extensions) => extensions
                .into_iter()
                .map(|mut item| {
                    item.title = exact(&item.title);
                    item.button = exact(&item.button);
                    item.target = exact(&crate::extensions::target_words(&item.target));
                    item
                })
                .collect(),
            Err(_) => return unavailable(),
        };
    let calls = Calls::of(&workflows, &agent_tools);
    let mut view = RightsView {
        rules_available: false,
        rules: Vec::new(),
        workflows,
        agent_tools,
        extensions,
    };
    if let Some(conversations) = &state.conversations {
        // Every persona's service reads the same permission database.
        if let Some((_, service)) = conversations.host.services().first() {
            view.rules = match rules(&conversations.host, service, &calls).await {
                Ok(rules) => rules,
                Err(error) => {
                    tracing::error!(%error, "reading the permission rules failed");
                    return unavailable();
                }
            };
            view.rules_available = true;
        }
    }
    Json(view).into_response()
}

/// `DELETE /api/v1/admin/rights/rules/{id}`: `204` once revoked; `404 not_found` for no such
/// rule in effect; `409 not_a_grant` for a deny or ask rule; `503`.
pub(super) async fn withdraw_rule(
    State(state): State<HostState>,
    id: Result<Path<i64>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Some(service) = state
        .conversations
        .as_ref()
        .and_then(|conversations| conversations.host.services().into_iter().next())
        .map(|(_, service)| service)
    else {
        return no_conversations();
    };
    match service.withdraw_permission_grant(id).await {
        Ok(Withdrawal::Withdrawn) => {
            tracing::info!(rule = id, "the owner withdrew a saved permission rule");
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(Withdrawal::Unknown) => problem::not_found(),
        Ok(Withdrawal::NotAGrant) => problem::problem(StatusCode::CONFLICT, "not_a_grant", vec![]),
        Err(error) => {
            tracing::error!(%error, "withdrawing a permission rule failed");
            unavailable()
        }
    }
}

/// `DELETE /api/v1/admin/rights/extensions/{id}`: `204` once the button asks again; `404
/// not_found` when there is no such word; `503`.
pub(super) async fn withdraw_extension(
    State(state): State<HostState>,
    id: Result<Path<i64>, PathRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    match state.engine.withdraw_extension_waiver(id).await {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "withdrawing an extension's right failed");
            unavailable()
        }
    }
}

/// `POST /api/v1/admin/rights/workflows/{id}/withdraw` with `{"kind","target"}`: `204` once
/// revoked and journalled; `400 malformed`; `404 not_found` when the workflow holds no such
/// right (unknown, or already withdrawn); `503`.
pub(super) async fn withdraw_right(
    State(state): State<HostState>,
    id: Result<Path<String>, PathRejection>,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let Ok(Path(id)) = id else {
        return problem::not_found();
    };
    let Ok(body) = body else {
        return problem::malformed();
    };
    if !json_object(&body) {
        return problem::malformed();
    }
    let Ok(WorkflowRightWithdrawal { kind, target }) = serde_json::from_slice(&body) else {
        return problem::malformed();
    };
    match state
        .engine
        .withdraw_workflow_right(&id, kind, &target)
        .await
    {
        Ok(true) => StatusCode::NO_CONTENT.into_response(),
        Ok(false) => problem::not_found(),
        Err(error) => {
            tracing::error!(%error, "withdrawing a workflow right failed");
            unavailable()
        }
    }
}
