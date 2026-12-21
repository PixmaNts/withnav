//! The rights the owner granted beyond the personas' definitions, and taking them back (class
//! Owner for all three routes). Two kinds exist: the allow rules an "Always" answer saved in the
//! permission database, and the rights of approved workflow versions in engine.db. Both are read
//! by the next call, so a withdrawal needs no restart. Nothing here creates or widens a right:
//! deny and ask rules are restrictions, so they are neither listed nor removable.
//!
//! The assistant has no configuration file that writes permission rules.

use assistant_api::web::{
    RightsView, RuleGrantItem, WorkflowRightItem, WorkflowRightKind, WorkflowRightWithdrawal,
};
use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{BytesRejection, PathRejection};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use withnav_harness::permission::rules::{Grant, RuleOrigin, RuleScope, Withdrawal};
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
        .services
        .keys()
        .filter(|persona| {
            let inside = |folder: &std::path::Path| {
                host.files
                    .get(*persona)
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

fn rule_item(host: &HostCore, grant: Grant, workflows: &[WorkflowRightItem]) -> RuleGrantItem {
    let Grant { rule, last_used_at } = grant;
    let (scope, folder, personas) = reach(host, &rule.scope);
    let affects = workflows
        .iter()
        .filter(|right| {
            right.kind == WorkflowRightKind::Tool
                && right.withdrawn_at.is_none()
                && right.state == "enabled"
                && right.persona.as_ref().is_some_and(|p| personas.contains(p))
                && right
                    .target
                    .split_once('/')
                    .is_some_and(|(server, tool)| rule.action == format!("mcp__{server}__{tool}"))
        })
        .map(|right| right.workflow.clone())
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
        affects,
    }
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
    let mut view = RightsView {
        rules_available: false,
        rules: Vec::new(),
        workflows,
    };
    if let Some(conversations) = &state.conversations {
        // Every persona's service reads the same permission database.
        if let Some(service) = conversations.host.services.values().next() {
            let grants = match service.permission_grants().await {
                Ok(grants) => grants,
                Err(error) => {
                    tracing::error!(%error, "reading the permission rules failed");
                    return unavailable();
                }
            };
            view.rules = grants
                .into_iter()
                .map(|grant| rule_item(&conversations.host, grant, &view.workflows))
                .collect();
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
        .and_then(|conversations| conversations.host.services.values().next())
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
