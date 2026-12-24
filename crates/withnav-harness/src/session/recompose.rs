//! An open root session takes up its service's latest composition: the contract, the agent, the
//! tools (MCP included) and the persona's model, keeping its history. A conversation that chose
//! its own model keeps it. The conversation is told which tools came and went, and so is the model.

use std::sync::{Arc, Mutex};

use serde_json::json;
use tokio_util::sync::CancellationToken;
use ulid::Ulid;

use super::service::{SelectedModel, Service, SessionId};
use super::store::ModelSource;
use crate::agent::actor::AgentActor;
use crate::bus::event::EventKind;
use crate::bus::runtime::model::SelectionRequest;
use crate::bus::runtime::recompose::Recomposer;
use crate::bus::runtime::{RuntimeStatus, mcp_tools};
use crate::bus::sequencer::{Candidate, Sequencer};
use crate::mcp::InstalledTools;

/// What a recomposition needs of the session it rebuilds.
pub(super) struct OpenSession {
    pub id: SessionId,
    pub editor: bool,
    pub incarnation: Ulid,
    pub selected: Arc<Mutex<SelectedModel>>,
    pub mcp_tools: InstalledTools,
}

impl Service {
    pub(super) fn recomposer(&self, session: OpenSession, built_with: u64) -> Recomposer {
        let service = self.clone();
        let session = Arc::new(session);
        let (refreshing, refreshed) = (self.clone(), session.clone());
        Recomposer::new(
            self.compositions(),
            built_with,
            Box::new(move |actor, status, sequencer, cancel| {
                let (service, session) = (service.clone(), session.clone());
                Box::pin(async move {
                    service
                        .recompose(&session, actor, status, sequencer, cancel)
                        .await;
                })
            }),
            Box::new(move |actor, status| {
                refreshing.follow_provider(&refreshed, actor, status);
            }),
        )
    }

    /// Takes up the running model's provider as the catalogue and the keys now hold it: its
    /// address, headers or key, under the same provider id. Only for a host with a gate, which
    /// refuses whatever no longer matches; WithNav keeps what the session started with.
    fn follow_provider(
        &self,
        session: &OpenSession,
        actor: &mut AgentActor,
        status: &Arc<RuntimeStatus>,
    ) {
        if self.client_cache.gate().is_none() {
            return;
        }
        let Some(workspace) = self.handle(session.id).map(|handle| handle.workspace) else {
            return;
        };
        let mut selected = session.selected.lock().unwrap_or_else(|e| e.into_inner());
        let Ok((resolved, _)) = self.resolve_model(&workspace, &selected.alias) else {
            return;
        };
        let Ok(api_key) = crate::provider::auth::resolve_key(
            &self.config().config_dir,
            &resolved.provider_name,
            resolved.provider.api_key_env.as_deref(),
        ) else {
            return;
        };
        actor.provider = resolved.provider.clone();
        actor.api_key = api_key.clone();
        if let Some(confirmed) = status
            .confirmed_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
            .filter(|confirmed| confirmed.alias == selected.alias)
        {
            confirmed.reader = crate::provider::openai::Reader::new(&resolved.provider, &api_key);
        }
        if let Some(execution) = &mut selected.execution {
            let execution = Arc::make_mut(execution);
            execution.resolved.provider = resolved.provider;
            execution.api_key = api_key;
        }
    }

    async fn recompose(
        &self,
        session: &OpenSession,
        actor: &mut AgentActor,
        status: &Arc<RuntimeStatus>,
        sequencer: &Sequencer,
        cancel: &CancellationToken,
    ) {
        let (selected_provenance, execution) = {
            let selected = session.selected.lock().unwrap_or_else(|e| e.into_inner());
            (selected.provenance.clone(), selected.execution.clone())
        };
        let Some(execution) = execution else {
            return;
        };
        // Read now: the host may have moved the folder since the session was built.
        let Some(workspace) = self.handle(session.id).map(|handle| handle.workspace) else {
            return;
        };
        let former = status.selection.current();
        let agents = self.load_agents(&workspace, session.id, false).await;
        let role = agents
            .get(former.id.as_str())
            .cloned()
            .unwrap_or_else(|| former.clone());
        let skills = self.session_skills(&workspace, session.id).await;
        let (host, inventory) = self.composition_and_inventory();
        let offered = status.offered();
        session.mcp_tools.replace(inventory);
        let mut fresh = super::actor::build_actor(
            &workspace,
            &self.config().config_dir,
            execution.resolved.clone(),
            execution.api_key.clone(),
            actor.cancel.clone(),
            &session.mcp_tools.get(),
            self.client_cache.clone(),
        );
        fresh.tool_context.secrets = actor.tool_context.secrets.clone();
        self.register_root_tools(&mut fresh, session.id, &role);
        if let Some(skills) = skills {
            fresh.set_skills(skills);
        }
        self.add_scratch(&mut fresh, &execution);
        fresh.permission_dirs = crate::agent::actor::PermissionDirs {
            config: Some(self.config().config_dir.clone()),
            data: Some(self.config().data_dir.clone()),
            temp: crate::permission::floor::system_temp_roots(),
        };
        self.configure_actor(
            &super::hooks::StartedSession {
                id: session.id,
                workspace: workspace.clone(),
                editor: session.editor,
                resumed: true,
                incarnation: session.incarnation,
            },
            &mut fresh,
        );
        fresh.registry.retain(|name| host.permits(name));

        let review = self
            .capture_preparation(&workspace)
            .map(|captured| super::service::review_mode(&captured.settings));
        if let Ok(review) = review {
            actor.review = review;
            status.clear_review_starter();
            self.install_permission_review(
                status, sequencer, cancel, session.id, &workspace, review,
            );
        }
        if let Err(error) = self.apply_compaction_settings(actor, &workspace).await {
            tracing::warn!(session = %session.id, %error, "the compaction settings are not taken up");
        }
        // With no watchdog to judge it, a turn keeps the fixed limit a new session gets.
        if host.only_model.is_some() && actor.max_steps == usize::MAX {
            actor.max_steps = crate::agent::run_loop::WATCHDOG_FALLBACK_STEPS;
        }
        actor.compaction_decision = None;
        if host.only_model.is_none() {
            actor.compaction_decision = super::service::compaction_decision(
                self.config().models_path.as_deref(),
                &workspace,
                self.config(),
                session.id,
                self.client_cache.clone(),
            );
        }
        actor.registry = fresh.registry;
        actor.tool_context = fresh.tool_context;
        actor.scratch_roots = fresh.scratch_roots;
        actor.permission_dirs = fresh.permission_dirs;
        actor.skills = fresh.skills;
        actor.host = host;
        status.set_contract(Arc::clone(&actor.host.contract));
        status.selection.recompose(agents, role.clone());
        actor.role = Some(role.clone());

        let own_model =
            selected_provenance.is_some_and(|provenance| provenance.model == ModelSource::Override);
        // A restricted conversation leaves any model but its host's and the one he confirmed.
        let running = session
            .selected
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .alias
            .clone();
        let confirmed = status
            .confirmed_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|confirmed| confirmed.alias == running);
        let elsewhere = actor
            .host
            .only_model
            .clone()
            .filter(|only| !only.is_empty() && *only != running && !confirmed);
        if elsewhere.is_some() || (former.model != role.model && !own_model) {
            let request = SelectionRequest {
                command: if elsewhere.is_some() {
                    "model"
                } else {
                    "agent"
                }
                .into(),
                alias: elsewhere.unwrap_or_default(),
                target_agent: Some(role.id.to_string()),
                requesting_agent: role.id.to_string(),
                variant: None,
            };
            if let Err(error) = crate::bus::runtime::model::run(
                actor,
                status,
                sequencer,
                cancel,
                &request,
                Ulid::generate(),
            )
            .await
            {
                let _ = sequencer.publish(Candidate::new(
                    EventKind::CommandResult,
                    json!({"operation_id": Ulid::generate(), "name": "model", "ok": false,
                           "error": error}),
                ));
            }
        }

        mcp_tools::tell(actor, status, sequencer, "tools_changed", &offered, &[]);
    }
}
