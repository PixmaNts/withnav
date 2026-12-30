//! Workspace-owned execution, shared by session admission and Studio.
use super::{
    client::WithNavDecisionClient,
    profile::FlowProfile,
    records::Records,
    runtime::{FlowRuntime, InstinctSetup, NoEffects},
    store::FlowStore,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

pub struct Host {
    pub config: PathBuf,
    pub data: PathBuf,
    models: Option<PathBuf>,
    pub client_cache: Arc<crate::provider::openai::ClientCache>,
    /// The catalogue, built-ins and inputs every workspace store of this host loads with.
    profile: Arc<FlowProfile>,
    workspaces: Mutex<BTreeMap<PathBuf, Workspace>>,
    /// Set while the sessions are restricted to their own model: no decision model is asked.
    decisions_closed: Arc<std::sync::atomic::AtomicBool>,
}

struct Workspace {
    store: Arc<FlowStore>,
    runtime: Option<Arc<FlowRuntime>>,
    records: Arc<Records>,
    diagnostic: Option<instinct_flow::Diagnostic>,
}
impl std::fmt::Debug for Host {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FlowHost")
    }
}
impl Host {
    pub fn shutdown(&self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        for entry in self
            .workspaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
        {
            entry
                .records
                .shutdown(deadline.saturating_duration_since(std::time::Instant::now()));
        }
    }
    /// Stops, or resumes, asking the decision model, in every workspace's flows at once.
    pub fn close_decisions(&self, closed: bool) {
        self.decisions_closed
            .store(closed, std::sync::atomic::Ordering::Release);
    }
    /// WithNav's flow host.
    pub fn new(
        config: PathBuf,
        data: PathBuf,
        models: Option<PathBuf>,
        client_cache: Arc<crate::provider::openai::ClientCache>,
    ) -> Self {
        Self::with_profile(config, data, models, client_cache, FlowProfile::withnav())
    }
    /// [`Self::new`] for a host with its own catalogue, built-ins and workspace inputs.
    pub fn with_profile(
        config: PathBuf,
        data: PathBuf,
        models: Option<PathBuf>,
        client_cache: Arc<crate::provider::openai::ClientCache>,
        profile: Arc<FlowProfile>,
    ) -> Self {
        Self {
            config,
            data,
            models,
            client_cache,
            profile,
            workspaces: Mutex::default(),
            decisions_closed: Arc::default(),
        }
    }
    fn workspace(&self, path: &Path) -> PathBuf {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
    /// The runtime of `workspace` over its flows and records, with the decision model as
    /// `models.json` and `config.json` name it now.
    fn runtime_over(
        &self,
        workspace: &Path,
        store: &Arc<FlowStore>,
        records: &Arc<Records>,
    ) -> (Option<Arc<FlowRuntime>>, Option<instinct_flow::Diagnostic>) {
        let models =
            crate::provider::config::load_models(self.models.as_deref(), workspace, &self.config)
                .map(|(models, _)| models);
        let client = models
            .as_ref()
            .map_err(|_| anyhow::anyhow!("catalogue unavailable"))
            .and_then(|models| {
                WithNavDecisionClient::new(models, &self.config, self.client_cache.clone())
            });
        let mut instinct = InstinctSetup::Ready;
        let (client, diagnostic): (Arc<dyn instinct_flow::DecisionClient>, _) = match client {
            Ok(client) => (Arc::new(client), None),
            Err(_) => {
                instinct = match crate::layers::instinct_problem(&self.config, models.as_ref().ok())
                {
                    Some(reason) => InstinctSetup::Broken(reason),
                    None => InstinctSetup::Unset,
                };
                // Provider errors can contain destinations or credentials; expose a fixed message.
                tracing::warn!(
                    "instinct client unavailable; flow decisions use provider-error fallback"
                );
                (
                    Arc::new(super::client::UnavailableClient),
                    Some(instinct_flow::Diagnostic::new(
                        "io",
                        "instinct client unavailable; decisions use provider-error fallback",
                        "instinct",
                    )),
                )
            }
        };
        let runtime = Some(Arc::new(
            FlowRuntime::new(store.clone(), client, Arc::new(NoEffects))
                .with_records(records.clone())
                .with_instinct(instinct)
                .with_closed_switch(self.decisions_closed.clone()),
        ));
        (runtime, diagnostic)
    }
    /// Takes up the decision model as saved since: the sessions opened from now on judge with it.
    pub fn reload_clients(&self) {
        let mut workspaces = self.workspaces.lock().unwrap_or_else(|e| e.into_inner());
        for (path, entry) in workspaces.iter_mut() {
            (entry.runtime, entry.diagnostic) =
                self.runtime_over(path, &entry.store, &entry.records);
        }
    }
    fn entry(&self, workspace: PathBuf) -> Workspace {
        let store = Arc::new(FlowStore::with_profile(
            workspace.clone(),
            self.config.clone(),
            self.data.clone(),
            self.profile.clone(),
        ));
        let records = Arc::new(Records::new(&self.data, &workspace));
        let (runtime, diagnostic) = self.runtime_over(&workspace, &store, &records);
        Workspace {
            store,
            runtime,
            records,
            diagnostic,
        }
    }
    /// Reloads the flows of every workspace this host has loaded and returns the workspaces whose
    /// reload failed, with the reason. A revoked validation applies to a global flow in every
    /// workspace and to a workspace flow wherever that workspace is loaded; reloading them all is
    /// what makes a revocation take effect for running sessions without a restart, whichever
    /// directory the revocation came from.
    pub fn reload_all(&self) -> Vec<(PathBuf, String)> {
        let stores: Vec<(PathBuf, Arc<FlowStore>)> = self
            .workspaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(path, entry)| (path.clone(), entry.store.clone()))
            .collect();
        stores
            .into_iter()
            .filter_map(|(path, store)| {
                store
                    .reload()
                    .err()
                    .map(|error| (path, error.reason.replace('_', " ")))
            })
            .collect()
    }
    pub fn diagnostics(&self, path: &Path) -> Vec<instinct_flow::Diagnostic> {
        let workspace = self.workspace(path);
        let mut workspaces = self.workspaces.lock().unwrap_or_else(|e| e.into_inner());
        let entry = workspaces
            .entry(workspace.clone())
            .or_insert_with(|| self.entry(workspace));
        entry
            .diagnostic
            .clone()
            .into_iter()
            .chain(entry.store.reload_diagnostics())
            .collect()
    }
    pub fn records(&self, path: &Path) -> Arc<Records> {
        let workspace = self.workspace(path);
        self.workspaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(workspace.clone())
            .or_insert_with(|| self.entry(workspace))
            .records
            .clone()
    }
    pub fn store(&self, path: PathBuf) -> Arc<FlowStore> {
        let workspace = self.workspace(&path);
        self.workspaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(workspace.clone())
            .or_insert_with(|| self.entry(workspace))
            .store
            .clone()
    }
    pub fn runtime(&self, path: &Path) -> Option<Arc<FlowRuntime>> {
        let workspace = self.workspace(path);
        self.workspaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(workspace.clone())
            .or_insert_with(|| self.entry(workspace))
            .runtime
            .clone()
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn inject_client(&self, path: &Path, client: Arc<dyn instinct_flow::DecisionClient>) {
        let workspace = self.workspace(path);
        let store = self.store(workspace.clone());
        let records = self.records(&workspace);
        let runtime = Arc::new(
            FlowRuntime::new(store.clone(), client, Arc::new(NoEffects))
                .with_records(records.clone()),
        );
        self.workspaces.lock().unwrap().insert(
            workspace,
            Workspace {
                store,
                runtime: Some(runtime),
                records,
                diagnostic: None,
            },
        );
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn content(action: &str) -> super::super::store::Content {
        let params = if action == "no_objection" {
            ""
        } else {
            "note='guard'\n"
        };
        super::super::store::Content::Toml {
            toml: format!(
                "[flow]\nversion=1\nname='guard'\non='tool.pre_call'\nblocking=true\nbudget_ms=100\nstart=['a']\n[[node]]\nid='a'\ntype='action'\naction='{action}'\n[node.params]\n{params}"
            ),
            templates: BTreeMap::new(),
        }
    }
    async fn verdict(runtime: &FlowRuntime) -> super::super::runtime::FlowVerdict {
        runtime
            .tool_pre_call(
                super::super::runtime::ToolCallContextLike {
                    call_id: "x".into(),
                    tool: "read".into(),
                    args: serde_json::json!({}),
                    agent: "build".into(),
                    workspace: runtime.store.workspace.clone(),
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await
    }
    #[tokio::test]
    async fn independent_hosts_reload_on_next_event_and_keep_invalid_snapshot() {
        use super::super::{
            runtime::FlowVerdict,
            store::{Content, Location},
        };
        let temp = tempfile::tempdir().unwrap();
        let a = Host::new(
            temp.path().join("config"),
            temp.path().join("data"),
            None,
            Arc::new(crate::provider::openai::ClientCache::new()),
        );
        let b = Host::new(
            a.config.clone(),
            a.data.clone(),
            None,
            Arc::new(crate::provider::openai::ClientCache::new()),
        );
        let store = a.store(temp.path().into());
        let runtime = b.runtime(temp.path()).unwrap();
        let doc = store
            .save("guard", Location::Global, None, content("deny"))
            .unwrap();
        assert_eq!(verdict(&runtime).await, FlowVerdict::Allow);
        store.validate_test_documents();
        store.reload().unwrap();
        assert!(matches!(verdict(&runtime).await, FlowVerdict::Deny { .. }));
        let next = store
            .save(
                "guard",
                Location::Global,
                Some(&doc.revision),
                content("no_objection"),
            )
            .unwrap();
        assert!(matches!(verdict(&runtime).await, FlowVerdict::Deny { .. }));
        store.validate_test_documents();
        store.reload().unwrap();
        // A publishes a valid set; an external editor corrupts the file before B evaluates.
        store
            .save(
                "guard",
                Location::Global,
                Some(&next.revision),
                Content::Toml {
                    toml: "invalid".into(),
                    templates: BTreeMap::new(),
                },
            )
            .unwrap();
        assert_eq!(verdict(&runtime).await, FlowVerdict::Allow);
        assert!(!b.diagnostics(temp.path()).is_empty());
        store.reload().unwrap();
        let dir =
            super::super::fs::Directory::private(&a.data.join("flows/reload"), false).unwrap();
        let marker = dir
            .names()
            .unwrap()
            .into_iter()
            .find(|n| !n.starts_with('.'))
            .unwrap();
        let generation: serde_json::Value =
            serde_json::from_str(&dir.read(&marker, 1024, true).unwrap()).unwrap();
        assert_eq!(generation["generation"], 3);
        assert!(
            time::OffsetDateTime::parse(
                generation["reloaded_at"].as_str().unwrap(),
                &time::format_description::well_known::Rfc3339
            )
            .is_ok()
        );
    }
    #[tokio::test]
    async fn reloading_a_global_flow_reaches_other_loaded_workspaces_on_the_next_event() {
        use super::super::{runtime::FlowVerdict, store::Location};
        let temp = tempfile::tempdir().unwrap();
        let first = temp.path().join("first");
        let second = temp.path().join("second");
        std::fs::create_dir(&first).unwrap();
        std::fs::create_dir(&second).unwrap();
        let host = Host::new(
            temp.path().join("config"),
            temp.path().join("data"),
            None,
            Arc::new(crate::provider::openai::ClientCache::new()),
        );
        let other_host = Host::new(
            host.config.clone(),
            host.data.clone(),
            None,
            host.client_cache.clone(),
        );
        let store = host.store(first.clone());
        let runtimes = [
            host.runtime(&second).unwrap(),
            other_host.runtime(&second).unwrap(),
        ];
        let denies = async || {
            let mut denies = vec![];
            for runtime in &runtimes {
                denies.push(matches!(verdict(runtime).await, FlowVerdict::Deny { .. }));
            }
            denies
        };
        let save = |name: &str, revision: Option<&str>, action: &str, note: &str| {
            let super::super::store::Content::Toml { toml, templates } = content(action) else {
                unreachable!()
            };
            let toml = toml
                .replace("name='guard'", &format!("name='{name}'"))
                .replace("note='guard'", &format!("note='{note}'"));
            store
                .save(
                    name,
                    Location::Global,
                    revision,
                    super::super::store::Content::Toml { toml, templates },
                )
                .unwrap()
                .revision
        };
        let validate = |name: &str, revision: &str| {
            store
                .validate_version(name, Location::Global, revision)
                .unwrap()
        };

        let guard = save("guard", None, "deny", "guard");
        validate("guard", &guard);
        assert_eq!(denies().await, [false, false], "validated, not reloaded");
        store.reload().unwrap();
        assert_eq!(denies().await, [true, true]);

        // The deny flow is reworded and saved, not validated yet: its validated version keeps
        // deciding whatever happens to another flow, until a reload.
        let reworded = save("guard", Some(&guard), "deny", "reworded");
        let other = save("other", None, "no_objection", "");
        validate("other", &other);
        assert_eq!(denies().await, [true, true], "another flow was validated");
        store.delete("other", Location::Global, &other).unwrap();
        assert_eq!(denies().await, [true, true], "another flow was deleted");
        validate("guard", &reworded);
        store.reload().unwrap();
        assert_eq!(denies().await, [true, true]);

        store.delete("guard", Location::Global, &reworded).unwrap();
        assert_eq!(denies().await, [true, true], "deleted, not reloaded");
        store.reload().unwrap();
        assert_eq!(denies().await, [false, false]);

        let guard = save("guard", None, "deny", "guard");
        validate("guard", &guard);
        store.reload().unwrap();
        assert_eq!(denies().await, [true, true]);
        let permissions = crate::permission::store::PermissionStore::open(&host.data).unwrap();
        for approval in permissions.list_validations().unwrap() {
            permissions.revoke_validation(approval.id).unwrap();
        }
        store.reload().unwrap();
        assert_eq!(denies().await, [false, false], "revoked and reloaded");
    }

    #[tokio::test]
    async fn independent_hosts_revoke_workspace_runs_even_when_reload_is_invalid() {
        use super::super::{
            runtime::FlowVerdict,
            store::{Content, Location},
        };
        let temp = tempfile::tempdir().unwrap();
        let a = Host::new(
            temp.path().join("config"),
            temp.path().join("data"),
            None,
            Arc::new(crate::provider::openai::ClientCache::new()),
        );
        let b = Host::new(
            a.config.clone(),
            a.data.clone(),
            None,
            Arc::new(crate::provider::openai::ClientCache::new()),
        );
        let store = a.store(temp.path().into());
        let runtime = b.runtime(temp.path()).unwrap();
        store
            .save("guard", Location::Workspace, None, content("deny"))
            .unwrap();
        store.validate_test_documents();
        store.reload().unwrap();
        assert!(matches!(verdict(&runtime).await, FlowVerdict::Deny { .. }));
        store
            .save(
                "broken",
                Location::Global,
                None,
                Content::Toml {
                    toml: "invalid".into(),
                    templates: BTreeMap::new(),
                },
            )
            .unwrap();
        let permissions = crate::permission::store::PermissionStore::open(&a.data).unwrap();
        for approval in permissions.list_validations().unwrap() {
            permissions.revoke_validation(approval.id).unwrap();
        }
        store.reload().unwrap();
        assert_eq!(verdict(&runtime).await, FlowVerdict::Allow);
        assert!(!runtime.store.reload_diagnostics().is_empty());
    }
    // Given a validated global flow that denies, loaded in two workspaces of one host
    // When its validation is revoked and the host reloads every loaded workspace
    // Then neither workspace keeps running the revoked flow
    #[tokio::test]
    async fn reload_all_applies_a_revocation_to_every_loaded_workspace() {
        use super::super::{runtime::FlowVerdict, store::Location};
        let temp = tempfile::tempdir().unwrap();
        let (first, second) = (temp.path().join("first"), temp.path().join("second"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let host = Host::new(
            temp.path().join("config"),
            temp.path().join("data"),
            None,
            Arc::new(crate::provider::openai::ClientCache::new()),
        );
        let store = host.store(first.clone());
        store
            .save("guard", Location::Global, None, content("deny"))
            .unwrap();
        store.validate_test_documents();
        assert!(host.reload_all().is_empty());
        let runtimes = [
            host.runtime(&first).unwrap(),
            host.runtime(&second).unwrap(),
        ];
        for runtime in &runtimes {
            assert!(matches!(verdict(runtime).await, FlowVerdict::Deny { .. }));
        }
        let permissions = crate::permission::store::PermissionStore::open(&host.data).unwrap();
        for approval in permissions.list_validations().unwrap() {
            permissions.revoke_validation(approval.id).unwrap();
        }
        assert!(host.reload_all().is_empty());
        for runtime in &runtimes {
            assert_eq!(verdict(runtime).await, FlowVerdict::Allow);
        }
    }
    #[test]
    fn editor_adapter_observes_shared_host_reload() {
        let temp = tempfile::tempdir().unwrap();
        let host = Host::new(
            temp.path().join("config"),
            temp.path().join("data"),
            None,
            Arc::new(crate::provider::openai::ClientCache::new()),
        );
        let runtime = host.runtime(temp.path()).unwrap();
        let editor = runtime.with_effects_adapter(Arc::new(NoEffects));
        let store = host.store(temp.path().canonicalize().unwrap());
        assert!(Arc::ptr_eq(&editor.store, &store));
        let text = "[flow]\nversion=1\nname='editor'\non='save'\nstart=['a']\n[[node]]\nid='a'\ntype='action'\naction='log'\n[node.params]\ntext='test'\n";
        let saved = store
            .save(
                "editor",
                super::super::store::Location::Global,
                None,
                super::super::store::Content::Toml {
                    toml: text.into(),
                    templates: BTreeMap::new(),
                },
            )
            .unwrap();
        store.validate_test_documents();
        store.reload().unwrap();
        assert!(
            editor.store.snapshot()["editor"]
                .compiled
                .definition()
                .flow
                .enabled
        );
        store
            .save(
                "editor",
                super::super::store::Location::Global,
                Some(&saved.revision),
                super::super::store::Content::Toml {
                    toml: text.replace("on='save'", "on='save'\nenabled=false"),
                    templates: BTreeMap::new(),
                },
            )
            .unwrap();
        store.validate_test_documents();
        store.reload().unwrap();
        assert!(
            !editor.store.snapshot()["editor"]
                .compiled
                .definition()
                .flow
                .enabled
        );
    }
    #[tokio::test]
    async fn unavailable_client_keeps_deterministic_rules_and_decision_fallbacks() {
        let temp = tempfile::tempdir().unwrap();
        let host = Host::new(
            temp.path().join("config"),
            temp.path().join("data"),
            Some(temp.path().join("missing-models.toml")),
            Arc::new(crate::provider::openai::ClientCache::new()),
        );
        let runtime = host.runtime(temp.path()).unwrap();
        assert!(!host.diagnostics(temp.path()).is_empty());
        for (name, node) in [
            (
                "deterministic",
                "type='action'\naction='deny'\n[node.params]\nnote='denied'",
            ),
            (
                "decision",
                "type='noul'\ninstructions='test'\nthreshold=0.5\n[node.inputs]\nx='session.agent'",
            ),
        ] {
            runtime.store.save(name, super::super::store::Location::Global, None, super::super::store::Content::Toml {
                toml: format!("[flow]\nversion=1\nname='{name}'\non='tool.pre_call'\nblocking=true\nbudget_ms=100\nstart=['a']\n[[node]]\nid='a'\n{node}\n"), templates: BTreeMap::new()
            }).unwrap();
        }
        runtime.store.validate_test_documents();
        runtime.store.reload().unwrap();
        let verdict = runtime
            .tool_pre_call(
                super::super::runtime::ToolCallContextLike {
                    call_id: "x".into(),
                    tool: "read".into(),
                    args: serde_json::json!({}),
                    agent: "build".into(),
                    workspace: temp.path().into(),
                },
                tokio_util::sync::CancellationToken::new(),
            )
            .await;
        assert!(matches!(
            verdict,
            super::super::runtime::FlowVerdict::Deny { .. }
        ));
        assert_eq!(
            runtime
                .client()
                .decide(
                    instinct_flow::protocol::DecisionRequest {
                        state: "",
                        questions: &BTreeMap::new()
                    },
                    &tokio_util::sync::CancellationToken::new(),
                    std::time::Instant::now()
                )
                .await
                .unwrap_err(),
            instinct_flow::DecisionError::ProviderError
        );
    }
}
