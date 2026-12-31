//! The rights the owner granted beyond the personas' definitions, and taking them back (class
//! Owner for all three routes). Two kinds exist: the allow rules an "Always" answer saved in the
//! permission database, and the rights of approved workflow versions in engine.db. Both are read
//! by the next call, so a withdrawal needs no restart. Nothing here creates or widens a right:
//! deny and ask rules are restrictions, so they are neither listed nor removable.
//!
//! Bosco has no configuration file that writes permission rules.

use std::collections::HashMap;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bosco_core::api::web::{
    AgentStepTools, RightsView, RuleGrantItem, WorkflowRightItem, WorkflowRightKind,
    WorkflowRightWithdrawal,
};
use bosco_core::display::exact;
use withnav_harness::error::ServerError;
use withnav_harness::permission::rules::{Grant, RuleOrigin, RuleScope, Withdrawal};
use withnav_harness::session::Service;
use withnav_harness::tools::{canonical_path, path_key};

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{Object, PathOf, engine_read};
use crate::persona_host::HostCore;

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

/// The action a workflow tool right is called under, when a written rule may be what lets it run:
/// an MCP tool, or the native `fetch`, which needs one for an address the definition does not
/// write or that is not public. The other native tools only read, with no rule.
fn called_action(right: &WorkflowRightItem) -> Option<String> {
    if right.kind != WorkflowRightKind::Tool {
        return None;
    }
    if right.target == "native:fetch" {
        return Some("fetch".into());
    }
    let (server, tool) = right.target.split_once('/')?;
    // An app's tool runs by the approval alone: no written rule decides it.
    if server.starts_with(bosco_core::app::WORKFLOW_SERVER) {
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
                        // Every kind of dangerous action is under the one action `danger`.
                        && (item.action != "danger" || other.pattern == item.pattern)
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

/// Both lists, or nothing when either cannot be read, so a partial list is never taken for all
/// there is.
pub(super) async fn view(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let engine = state.engine.clone();
    let (workflows, agent_tools, apps) = engine_read(engine, |engine| {
        Ok((
            engine.workflow_rights()?,
            engine.agent_step_tools()?,
            engine.app_waivers()?,
        ))
    })
    .await?;
    let apps = apps
        .into_iter()
        .map(|mut item| {
            item.title = exact(&item.title);
            item.button = exact(&item.button);
            item.target = exact(&crate::apps::target_words(&item.target));
            item
        })
        .collect();
    let calls = Calls::of(&workflows, &agent_tools);
    let mut view = RightsView {
        rules_available: false,
        rules: Vec::new(),
        workflows,
        agent_tools,
        apps,
    };
    if let Some(conversations) = &state.conversations {
        // Every persona's service reads the same permission database.
        if let Some((_, service)) = conversations.host.services().first() {
            view.rules = rules(&conversations.host, service, &calls)
                .await
                .map_err(problem::failed("reading the permission rules failed"))?;
            view.rules_available = true;
        }
    }
    Ok(Json(view))
}

/// `204` once revoked; `404 not_found` for no such rule in effect; `409 not_a_grant` for a deny
/// or ask rule.
pub(super) async fn withdraw_rule(
    State(state): State<HostState>,
    PathOf(id): PathOf<i64>,
) -> Result<StatusCode, Refusal> {
    let service = state
        .conversations
        .as_ref()
        .and_then(|conversations| conversations.host.services().into_iter().next());
    let Some((_, service)) = service else {
        return Err(problem::conversations_unavailable().into());
    };
    let withdrawn = service.withdraw_permission_grant(id).await;
    match withdrawn.map_err(problem::failed("withdrawing a permission rule failed"))? {
        Withdrawal::Withdrawn => {
            tracing::info!(rule = id, "the owner withdrew a saved permission rule");
            Ok(StatusCode::NO_CONTENT)
        }
        Withdrawal::Unknown => Err(problem::not_found().into()),
        Withdrawal::NotAGrant => Err(problem::conflict("not_a_grant").into()),
    }
}

/// `204` once the button asks again; `404 not_found` when there is no such word.
pub(super) async fn withdraw_app(
    State(state): State<HostState>,
    PathOf(id): PathOf<i64>,
) -> Result<StatusCode, Refusal> {
    revoked(state.engine.withdraw_app_waiver(id).await?)
}

/// With `{"kind","target"}`: `204` once revoked and journalled; `404 not_found` when the workflow
/// holds no such right (unknown, or already withdrawn).
pub(super) async fn withdraw_right(
    State(state): State<HostState>,
    PathOf(id): PathOf,
    Object(WorkflowRightWithdrawal { kind, target }): Object<WorkflowRightWithdrawal>,
) -> Result<StatusCode, Refusal> {
    let engine = state.engine;
    revoked(engine.withdraw_workflow_right(&id, kind, &target).await?)
}

fn revoked(found: bool) -> Result<StatusCode, Refusal> {
    if !found {
        return Err(problem::not_found().into());
    }
    Ok(StatusCode::NO_CONTENT)
}
