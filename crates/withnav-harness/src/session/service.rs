//! The session `Service`: a registry + router over per-session sequencer
//! and runtime handles. It processes NO events: it mints sessions (sequencer
//! spawned FIRST, `session.start` published, THEN the runtime task), answers
//! create/get, and hands teardown to [`super::lifecycle`]. No HTTP type
//! appears here, so the CLI and the HTTP adapter drive the same service.
//!
//! Two notions of "gone", which are NOT the same thing:
//!
//! - Runtime stopped: the in-memory actor and sequencer no longer exist, so
//!   nothing can be posted to the session. The registry entry is removed
//!   once `session.end` is stored.
//! - Conversation resumable: the SQLite store ([`super::store`]) holds
//!   the conversation, and is the only history. `POST /v1/sessions` with
//!   `resume` rebuilds a fresh actor and sequencer under the SAME id,
//!   continuing at `last_seq + 1`.
//!
//! `GET /v1/sessions/:id` and the SSE route answer a stored conversation
//! with no registry entry (stopped, or from before a restart) from the
//! store, as "stopped" at its `last_seq`; a message post to it is a 409
//! asking to resume first. Only an id the store does not know is a 404.
//!
//! Lifecycle gate: resume, close and delete take their conversation tree's
//! gate ([`super::gate`]) for their whole run, so an id never has two
//! runtimes and is never resumed while it is stopping or being deleted (the
//! resume waits, then proceeds). Other trees do not wait.
//!
//! Lock discipline: the registry is a `std::sync::Mutex`
//! whose critical sections are short and purely synchronous. Every `.await`
//! happens AFTER the guard is dropped — clone the [`SessionHandle`] (its
//! `mpsc::Sender` and [`Sequencer`] are `Clone`), release the lock, THEN
//! await. clippy's `await_holding_lock` lint enforces this.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use ulid::Ulid;

use super::actor::{build_actor, build_child_actor, start_candidate};
use super::config::SessionConfig;
use super::hooks::{NoHooks, SessionHooks, StartedSession};
use super::message::{MessageAccepted, accept};
use super::sender::SessionSender;
use super::store::{ChildLink, StoredSession};
#[cfg(any(test, feature = "test-support"))]
use super::test_points::ChildPreparationBarrier;
use super::test_points::{ParkPoint, TestPoints};
use crate::agent::actor::AgentActor;
use crate::agent::context::{ContextLimits, ContextSnapshot, ContextTracker};
use crate::agent::definitions::{AgentDefinition, AgentId, AgentRoots, Agents};
use crate::agent::instructions::Instructions;
use crate::agent::question::KeptRequest;
use crate::agent::selection::AgentSelection;
use crate::agent::skills::Skills;
use crate::bus::SessionBus;
use crate::bus::command::Command;
use crate::bus::event::EventKind;
use crate::bus::event::ROOT_ACTOR_ID;
use crate::bus::inbox::ActorInbox;
use crate::bus::runtime;
use crate::bus::sequencer::Candidate;
use crate::bus::sequencer::Sequencer;
use crate::error::ServerError;
use crate::provider::config::{ApiKind, ModelConfig, load_models};
use crate::provider::openai::ChatMessage;

/// A session id on the wire and in the registry.
pub type SessionId = Ulid;

/// Synchronously-readable lifecycle state of a LIVE registry entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lifecycle {
    /// Accepts commands and subscriptions.
    Active,
    /// Teardown started (stop/shutdown): new commands + subscriptions are
    /// rejected from here on.
    Stopping,
}

/// Everything needed to route to a live session. Cloned out of the registry
/// so no lock is ever held across an await.
#[derive(Clone)]
pub struct SessionHandle {
    pub(crate) flows: Option<Arc<crate::flows::runtime::FlowRuntime>>,
    pub(crate) skills: Arc<Skills>,
    pub(crate) publications: Arc<Mutex<Vec<CancellationToken>>>,
    pub incarnation: Ulid,
    /// Bounded per-actor command transport (message routes post here).
    pub inbox_tx: mpsc::Sender<Command>,
    /// The session's ONE authoritative event sequencer.
    pub sequencer: Sequencer,
    /// Fires on stop/shutdown; the runtime task tears the session down.
    pub session_cancel: CancellationToken,
    /// The runtime task's join handle, take-once: teardown awaits it so the
    /// interrupted turn's events are sequenced BEFORE the `session.end`
    /// fence. Shared so the registry's handle clones stay
    /// `Clone`; the fence races to take the same `Option`.
    pub runtime_task: Arc<Mutex<Option<tokio::task::JoinHandle<AgentActor>>>>,
    /// Always `agent:main` this slice (the single root actor).
    pub actor_id: String,
    pub lifecycle: Lifecycle,
    pub workspace: PathBuf,
    /// The alias and saved resolution the session talks to now: they change
    /// when `/model` switches it.
    pub selected: Arc<Mutex<SelectedModel>>,
    /// Typed decisions on permission requests, read by the runtime.
    pub permissions: mpsc::Sender<crate::bus::inbox::PermissionAnswer>,
    /// The runtime's view of its actor: pending `ask`, running turn.
    pub status: Arc<runtime::RuntimeStatus>,
    /// Owner of this session when it is a background child.
    pub parent_session_id: Option<SessionId>,
    /// The MCP tools this session's registry holds. A root session's are refreshed between
    /// two turns; a child is created from what its parent holds then and keeps it.
    pub(crate) mcp_tools: crate::mcp::InstalledTools,
}

pub use crate::bus::event::{SkillEntry, SkillsBody};

/// What the Captain answers a permission request with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptainAnswer {
    Decide(crate::agent::permissions::PermissionDecision),
    /// "Hold for me": stop the parallel review and keep the card for the Captain.
    Hold,
}

/// How a Captain's answer was taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnswerOutcome {
    Accepted,
    Held,
    /// The parallel review had already allowed the call: it runs, once.
    AlreadyStarted,
}

/// The model selection of a live session, as the service sees it: the alias,
/// its saved resolution, the variant chosen on it and what it offers are one
/// value, so a reader never combines the alias of one selection with the
/// variant of another. A model switch installs all of it under one lock.
#[derive(Debug, Clone)]
pub struct SelectedModel {
    pub provenance: Option<super::store::SelectionProvenance>,
    pub role: Arc<AgentDefinition>,
    pub agent: String,
    pub(crate) execution: Option<Arc<EffectiveExecution>>,
    pub alias: String,
    /// The saved resolution (identity, window, where the window came from)
    /// the session runs on.
    pub resolution: Option<Arc<crate::provider::catalog::ModelResolution>>,
    /// 1 for the first selection of the conversation, +1 for each switch.
    pub revision: u64,
    /// The variant selected on the alias (the one a change waiting for the
    /// running turn will apply included), with its override object.
    pub variant: runtime::SelectedVariant,
    /// What the alias offers as variants; replaced when an offer that was
    /// unknown at the start becomes known.
    pub(crate) offer: Arc<resolve::Offer>,
}

#[derive(Clone)]
pub(crate) struct EffectiveExecution {
    pub(crate) yolo: bool,
    pub(crate) scratch_choice: Vec<PathBuf>,
    pub(crate) resolved: crate::provider::config::ResolvedModel,
    pub(crate) api_key: String,
}

type ChildPolicy = (
    BTreeMap<String, bool>,
    bool,
    Option<String>,
    Vec<PathBuf>,
    bool,
    Arc<Vec<crate::mcp::McpTool>>,
);
impl std::fmt::Debug for EffectiveExecution {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EffectiveExecution { .. }")
    }
}

impl SelectedModel {
    /// One wire identity from the same committed selection snapshot.
    pub(crate) fn identity(&self) -> crate::bus::event::ModelIdentity {
        selection_identity(
            &self.agent,
            &self.alias,
            self.resolution.as_deref(),
            self.variant_name(),
            self.provenance.as_ref(),
        )
    }
    /// The name of the selected variant.
    pub fn variant_name(&self) -> Option<String> {
        self.variant.as_ref().map(|(name, _)| name.clone())
    }
}

fn selection_identity(
    agent: &str,
    model: &str,
    resolution: Option<&crate::provider::catalog::ModelResolution>,
    variant: Option<String>,
    provenance: Option<&super::store::SelectionProvenance>,
) -> crate::bus::event::ModelIdentity {
    let mut identity = match resolution {
        Some(r) => crate::bus::event::ModelIdentity::from_upstream(&r.provider, &r.model),
        None => crate::bus::event::ModelIdentity {
            model: model.into(),
            ..crate::bus::event::ModelIdentity::from_upstream("", "")
        },
    };
    identity.agent = Some(agent.into());
    identity.variant = variant;
    identity.source = provenance
        .and_then(|p| serde_json::to_value(p.model).ok())
        .and_then(|v| v.as_str().map(str::to_string));
    identity.variant_source = provenance
        .and_then(|p| serde_json::to_value(p.variant).ok())
        .and_then(|v| v.as_str().map(str::to_string));
    identity
}

impl SessionHandle {
    /// The model selection, read once: alias, resolution and revision always
    /// belong together.
    pub(crate) fn selected(&self) -> SelectedModel {
        self.lock_selected().clone()
    }

    /// The alias the session talks to now.
    pub fn model(&self) -> String {
        self.selected().alias
    }

    /// What the actor reports as doing in summaries and message acks:
    /// `"stopped"` once stopping has begun (new commands and subscriptions
    /// are rejected from there on), otherwise the runtime's live view of
    /// its actor. Stopped and stored conversations report `"stopped"`
    /// through the store instead.
    pub fn actor_state(&self) -> &'static str {
        match self.lifecycle {
            Lifecycle::Stopping => "stopped",
            Lifecycle::Active => self.status.actor_state(),
        }
    }

    /// Holds the selection while a reader looks at the other things that
    /// change with it (the context gauge). No `.await` while it is held.
    pub(crate) fn lock_selected(&self) -> MutexGuard<'_, SelectedModel> {
        match self.selected.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }
}

impl std::fmt::Debug for SessionHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionHandle")
            .field("incarnation", &self.incarnation)
            .field("actor_id", &self.actor_id)
            .field("lifecycle", &self.lifecycle)
            .field("actor_state", &self.actor_state())
            .field("workspace", &self.workspace)
            .field("model", &self.model())
            .finish_non_exhaustive()
    }
}

/// What a resume restores from the store: the row and the last transcript
/// snapshot. The envelopes stay in the store.
struct ResumedSession {
    meta: super::store::StoredSession,
    transcript: Vec<ChatMessage>,
    compaction: Option<crate::agent::compaction::Compaction>,
}

struct ChildReservation {
    slots: Arc<Mutex<HashMap<SessionId, usize>>>,
    parent: SessionId,
    committed: bool,
}
struct Publication(CancellationToken);
impl Drop for Publication {
    fn drop(&mut self) {
        self.0.cancel();
    }
}
// Session ids become visible before runtime registration. Publication owns
// teardown until this guard completes, so lifecycle callers cannot delete
// durable ownership underneath registration or failed-start cleanup.
pub(crate) struct ChildOperation {
    child: SessionId,
    operations: Arc<Mutex<HashMap<SessionId, CancellationToken>>>,
    done: CancellationToken,
}
impl Drop for ChildOperation {
    fn drop(&mut self) {
        self.done.cancel();
        self.operations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.child);
    }
}
impl Drop for ChildReservation {
    fn drop(&mut self) {
        if !self.committed {
            let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(count) = slots.get_mut(&self.parent) {
                *count = count.saturating_sub(1);
            }
        }
    }
}

struct PreparedSession {
    provenance: Option<super::store::SelectionProvenance>,
    assignment_warning: Option<String>,
    initial_override: Option<super::store::AgentOverride>,
    execution: Arc<EffectiveExecution>,
    session_id: SessionId,
    workspace: PathBuf,
    alias: String,
    editor: bool,
    resumed: Option<ResumedSession>,
    actor: AgentActor,
    agents: Arc<Agents>,
    role: Arc<AgentDefinition>,
    snapshot: crate::provider::catalog::ModelResolution,
    selected: runtime::SelectedVariant,
    offered: resolve::Offer,
    limits: ContextLimits,
    session_cancel: CancellationToken,
    expired: Vec<(Ulid, String, serde_json::Value)>,
    /// The turn of the permission request this resume holds again.
    asked_turn: Option<Ulid>,
    save_late: bool,
    child_parent: Option<SessionId>,
    mcp_tools: crate::mcp::InstalledTools,
    incarnation: Ulid,
    /// The composition count read before this session was built.
    built_with: u64,
}

/// The `GET /v1/sessions/:id` body, from the wire contract shared with clients.
pub use withnav_client_api::protocol::SessionMetadata;
pub type SessionSummary = SessionMetadata;

/// The session service: the registry plus the immutable config. Cheap to
/// clone (all fields are `Arc`).
#[derive(Clone, Debug)]
pub struct Service {
    pub(crate) memory: Arc<tokio::sync::OnceCell<Arc<crate::memory::MemoryStore>>>,
    pub(crate) mcp: Arc<crate::mcp::McpManager>,
    /// The Captain's secrets: every conversation's, and the saved workspace ones.
    pub(crate) secrets: Arc<crate::secrets::SecretStore>,
    /// Publishes the MCP servers' status to every live session.
    pub(super) mcp_bridge: Arc<super::mcp::McpBridge>,
    pub(crate) flows: Arc<crate::flows::host::Host>,
    _instance: Arc<super::instance::Instance>,
    /// The live sessions of this process; a closed session is removed.
    pub(super) sessions: Arc<Mutex<HashMap<SessionId, SessionHandle>>>,
    pub(crate) config: Arc<SessionConfig>,
    /// The conversation-history store: every conversation is persisted.
    pub(super) history: Arc<super::store::HistoryStore>,
    /// Image attachments: its own connection to the history database, so blobs never queue
    /// behind the history writer. `None` when the connection could not be opened.
    attachments: Option<Arc<super::attachments::AttachmentStore>>,
    /// Editor context injected by the host binary.
    hooks: Arc<dyn SessionHooks>,
    /// The folders the host moved, former path to current one. A session start holds it for
    /// reading until registered, a move holds it for writing: no start straddles a move.
    folders: Arc<tokio::sync::RwLock<HashMap<PathBuf, PathBuf>>>,
    /// The host's composition: contract, tool ceiling, agent roster, local instructions. Read
    /// when a session's actor is built (new, resumed, child): a session keeps the composition it
    /// was built with, and [`Service::replace_composition`] changes it for later builds only.
    host: Arc<std::sync::RwLock<Arc<crate::agent::host::HostComposition>>>,
    /// Counts the compositions and tool scopes installed; an open root session behind it takes
    /// the latest one up at its next message.
    compositions: Arc<std::sync::atomic::AtomicU64>,
    /// The lifecycle gates: resume, close and delete of one conversation
    /// tree run one at a time, so a session id never has two runtimes and is
    /// never resumed while it is being stopped or deleted; shutdown excludes
    /// them all.
    pub(super) gates: Arc<super::gate::LifecycleGates>,
    pub(super) admission_gate: Arc<tokio::sync::Mutex<()>>,
    /// Work admission for shutdown: whether the service is closing, and how many messages and
    /// root-session starts are in flight. The shutdown decision and every admission take this
    /// one lock, so a non-forced shutdown never interrupts work it did not see.
    pub(super) admission_state: Arc<std::sync::Mutex<AdmissionState>>,
    pub(super) subagent_slots: Arc<Mutex<HashMap<SessionId, usize>>>,
    pub(super) unpublished_children: Arc<Mutex<std::collections::HashSet<SessionId>>>,
    pub(crate) child_operations: Arc<Mutex<HashMap<SessionId, CancellationToken>>>,
    catalog: crate::provider::catalog::ModelCatalog,
    pub client_cache: Arc<crate::provider::openai::ClientCache>,
    preparation_snapshot: Option<Arc<resolve::PreparationConfig>>,
    /// The shadow goal checks of every root session: the one running, the recent starts.
    pub(super) goal_checks: Arc<super::goal_check::GoalChecks>,
    #[cfg_attr(not(any(test, feature = "test-support")), allow(dead_code))]
    pub(super) permission_reviews: Arc<super::permission_review::PermissionReviews>,
    /// Test seam: parks a command run between its work and the publication
    /// of its result, to interleave lifecycle changes deterministically.
    /// Test seam: parks a model switch after its store write and before its
    /// installation.
    #[cfg(test)]
    pub(super) install_barrier: Arc<Mutex<Option<Arc<super::run_command::Barrier>>>>,
    #[cfg(test)]
    pub(super) preparation_barrier: Arc<Mutex<Option<Arc<super::run_command::Barrier>>>>,
    #[cfg(test)]
    pub(super) publish_barrier: Arc<Mutex<Option<Arc<super::run_command::Barrier>>>>,
    pub(super) test_points: TestPoints,
}

#[derive(Debug, Default)]
pub(super) struct AdmissionState {
    pub(super) closing: bool,
    pub(super) pending: usize,
}

/// One admitted message or root-session start; the shutdown drain waits until none is left.
#[derive(Debug)]
pub(super) struct WorkTicket(Arc<std::sync::Mutex<AdmissionState>>);

impl Drop for WorkTicket {
    fn drop(&mut self) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        state.pending = state.pending.saturating_sub(1);
    }
}

impl Service {
    /// Admits one message or root-session start, unless shutdown has begun.
    pub(super) fn admit_work(&self) -> Result<WorkTicket, ServerError> {
        let mut state = self
            .admission_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if state.closing {
            return Err(ServerError::ShuttingDown);
        }
        state.pending += 1;
        Ok(WorkTicket(self.admission_state.clone()))
    }

    /// Starts closing the service, refusing new work from now on. Without `force` it refuses,
    /// and changes nothing, while a turn runs, a Captain message waits in an inbox, or a
    /// message or session start is being admitted: those would be interrupted by the drain.
    pub fn try_close(&self, force: bool) -> bool {
        let mut state = self
            .admission_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !force && (state.pending > 0 || self.is_turn_running()) {
            return false;
        }
        state.closing = true;
        true
    }

    /// Admissions still in flight.
    pub(super) fn pending_work(&self) -> usize {
        self.admission_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending
    }

    /// Probes for any held instance locks under `<database>.instances/`.
    pub fn check_legacy_instances(database: &std::path::Path) -> Result<(), String> {
        super::instance::check_legacy_instances(database)
    }

    /// Returns true if any active session currently has a turn running.
    pub fn is_turn_running(&self) -> bool {
        let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        sessions.values().any(|h| {
            // Queued first: the runtime marks its turn running before it takes a queued
            // Captain message off the count, so reading the count first and the running state
            // second cannot miss a message passing from one to the other.
            h.lifecycle == Lifecycle::Active
                && (h.status.has_queued_captain()
                    || h.status.selection.is_running()
                    || h.status.actor_state() == "running")
        })
    }

    /// Marks a session's turn as running for tests.
    #[doc(hidden)]
    pub async fn pin_session_turn(&self, session_id: SessionId) {
        let handle = self.sessions.lock().unwrap().get(&session_id).cloned();
        if let Some(handle) = handle {
            handle.status.selection.pin_turn().await;
        }
    }
    /// Debug-build readiness seam: tests create frozen registries only after discovery settles.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn mcp_statuses(&self) -> Vec<crate::mcp::ServerStatus> {
        self.mcp.statuses()
    }

    /// Every MCP server of this service as clients see it: redacted, bounded, versioned.
    /// Never waits for discovery.
    pub fn mcp_status(&self) -> crate::mcp::McpSnapshot {
        self.mcp.status_snapshot()
    }

    /// The MCP tools this service's ready servers admit, as `(server id, original name, wire
    /// name)`; see [`crate::mcp::McpManager::admitted_tools`]. Never waits for discovery.
    pub fn mcp_admitted_tools(&self) -> Vec<(String, String, String)> {
        self.mcp.admitted_tools()
    }

    pub async fn mcp_read_resource(
        &self,
        server_id: &str,
        uri: &str,
    ) -> Result<serde_json::Value, crate::mcp::McpUiError> {
        self.mcp.read_ui_resource(server_id, uri).await
    }

    /// The HTML and declared CSP of a `ui://` app resource, for serving it as a document.
    pub async fn mcp_read_app(
        &self,
        server_id: &str,
        uri: &str,
    ) -> Result<(String, serde_json::Value), crate::mcp::McpUiError> {
        self.mcp.read_app_resource(server_id, uri).await
    }

    /// See [`crate::mcp::McpManager::wait_until_settled`]. Only `nav run` waits:
    /// session creation in `nav serve` never blocks on MCP servers.
    pub async fn wait_for_mcp(&self) {
        self.mcp.wait_until_settled().await;
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn watchdog_natural_retained(&self, child: SessionId) {
        if let Some(handle) = self.handle(child) {
            handle.status.watchdog.natural_retained.notified().await;
        }
    }

    /// Called under admission: publication/teardown retains ownership until completion.
    pub(crate) fn own_child_operation(&self, child: SessionId) -> ChildOperation {
        let done = CancellationToken::new();
        let previous = self
            .child_operations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(child, done.clone());
        debug_assert!(previous.is_none(), "session already has a lifecycle owner");
        ChildOperation {
            child,
            operations: self.child_operations.clone(),
            done,
        }
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn expire_catalog_backoff(&self) {
        self.catalog.expire_failures();
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_negative_result_eligibility(
        &self,
        id: SessionId,
        barrier: ChildPreparationBarrier,
    ) -> Result<(), ServerError> {
        let handle = self
            .handle(id)
            .ok_or_else(|| ServerError::SessionNotFound(id.to_string()))?;
        handle
            .status
            .pause_negative_eligibility(barrier.reached, barrier.release);
        Ok(())
    }
    pub(super) async fn wait_child_operation(&self, id: SessionId) {
        let pending = {
            let _admission = self.admission_gate.lock().await;
            self.child_operations
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&id)
                .cloned()
        };
        // The publication worker never needs the lifecycle gate, and this
        // wait must not hold admission while the worker finishes its I/O.
        if let Some(pending) = pending {
            pending.cancelled().await;
        }
    }

    /// Whether an answer already holds the request waiting in `id`.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn permission_claimed(&self, id: SessionId) -> bool {
        self.handle(id)
            .is_some_and(|handle| handle.status.permission_claimed())
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn session_has_runtime(&self, id: SessionId) -> bool {
        self.handle(id).is_some()
    }
    /// The live handle of `id`, for the tests of the hosts built on this service.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn session_handle(&self, id: SessionId) -> Option<SessionHandle> {
        self.handle(id)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn session_is_cancelled(&self, id: SessionId) -> bool {
        self.handle(id)
            .is_some_and(|h| h.session_cancel.is_cancelled())
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn reserved_child_count(&self, parent: SessionId) -> usize {
        self.subagent_slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&parent)
            .copied()
            .unwrap_or(0)
    }

    /// The directories and model catalogue path this service was started with.
    pub fn config(&self) -> &SessionConfig {
        &self.config
    }

    /// Records the owner's word that `alias` may read the conversation `id`, though the host
    /// keeps its conversations to another model.
    pub fn confirm_reader(&self, id: SessionId, alias: &str) -> Result<(), ServerError> {
        let handle = self
            .handle(id)
            .ok_or_else(|| ServerError::SessionNotFound(id.to_string()))?;
        let (resolved, _) = self.resolve_model(&handle.workspace, alias)?;
        *handle
            .status
            .confirmed_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(runtime::ConfirmedReader {
            alias: alias.to_owned(),
            reader: crate::provider::openai::Reader::new(
                &resolved.provider,
                &crate::provider::auth::resolve_key(
                    &self.config.config_dir,
                    &resolved.provider_name,
                    resolved.provider.api_key_env.as_deref(),
                )?,
            ),
            model: resolved.model.model,
        });
        Ok(())
    }

    /// The composition the next session built by this service starts with.
    pub fn host(&self) -> Arc<crate::agent::host::HostComposition> {
        Arc::clone(&self.host.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// Composes with `host` the sessions built from now on (new, resumed, or children) and, from
    /// its next message, every open root session: a turn under way ends with what it had, and a
    /// child keeps what it was created with. The flow catalogue stays the one the service started
    /// with.
    pub fn replace_composition(&self, host: Arc<crate::agent::host::HostComposition>) {
        let mut current = self.host.write().unwrap_or_else(|e| e.into_inner());
        self.flows.close_decisions(host.only_model.is_some());
        *current = host;
        self.compositions
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }

    /// Connects what `scope` changes in the service's MCP servers, beside those in service; see
    /// [`crate::mcp::McpManager::stage`].
    pub async fn stage_tool_scope(
        &self,
        scope: crate::mcp::config::ToolScope,
    ) -> crate::mcp::StagedServers {
        self.mcp.stage(scope).await
    }

    /// Gives up servers staged and not installed.
    pub fn discard_tool_scope(&self, staged: crate::mcp::StagedServers) {
        self.mcp.discard(staged);
    }

    /// [`Self::replace_composition`] with the staged MCP servers, in one step: no session takes
    /// up one without the other. Returns the servers that could not be replaced.
    pub fn replace_composition_and_tools(
        &self,
        host: Arc<crate::agent::host::HostComposition>,
        staged: crate::mcp::StagedServers,
    ) -> Vec<crate::mcp::ScopeRefusal> {
        let refused = {
            let mut current = self.host.write().unwrap_or_else(|e| e.into_inner());
            self.flows.close_decisions(host.only_model.is_some());
            *current = host;
            // Counted before the servers are in service: a session that saw the new tools under
            // the former number would take them up without the rest of the composition.
            self.compositions
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.mcp.install(staged)
        };
        self.mcp.announce();
        refused
    }

    pub(super) fn compositions(&self) -> Arc<std::sync::atomic::AtomicU64> {
        self.compositions.clone()
    }

    /// The composition and the MCP tools installed with it.
    pub(super) fn composition_and_inventory(
        &self,
    ) -> (
        Arc<crate::agent::host::HostComposition>,
        Vec<crate::mcp::McpTool>,
    ) {
        let host = self.host.read().unwrap_or_else(|e| e.into_inner());
        (Arc::clone(&host), self.mcp.inventory())
    }

    /// The skills a session in `workspace` loads now; `None` when the settings cannot be read.
    pub(super) async fn session_skills(
        &self,
        workspace: &Path,
        session: SessionId,
    ) -> Option<crate::agent::skills::Skills> {
        let captured = self.capture_preparation(workspace).ok()?;
        let mut skills = self
            .load_skills(workspace, session, true, &captured.settings)
            .await;
        skills.validation = Arc::new(crate::agent::skills::validation::SkillValidation {
            data_dir: Some(self.config.data_dir.clone()),
            ..Default::default()
        });
        Some(skills)
    }

    pub(super) fn configure_actor(
        &self,
        session: &super::hooks::StartedSession,
        actor: &mut AgentActor,
    ) {
        self.hooks.configure_session_actor(session, actor);
    }

    /// The host moved the folder its conversations work in: those of `from`, open or stored,
    /// are now `to`'s. An open one works there from its next message, taken up with the
    /// composition installed after this call. A start under way is waited for; one still
    /// naming `from` later works in `to`.
    pub async fn move_workspace(&self, from: &Path, to: &Path) -> Result<(), ServerError> {
        let mut folders = self.folders.write().await;
        self.history
            .move_workspace(from.display().to_string(), to.display().to_string())
            .await
            .map_err(ServerError::History)?;
        for handle in self.lock_sessions().values_mut() {
            if handle.workspace == from {
                handle.workspace = to.to_path_buf();
            }
        }
        folders.remove(to);
        for moved in folders.values_mut().filter(|moved| *moved == from) {
            *moved = to.to_path_buf();
        }
        folders.insert(from.to_path_buf(), to.to_path_buf());
        Ok(())
    }

    /// The flow host of this service's sessions.
    pub fn flows(&self) -> &Arc<crate::flows::host::Host> {
        &self.flows
    }

    /// A service without any editor behaviour ([`NoHooks`]). Fails when
    /// the history database cannot be opened.
    pub fn new(
        config: SessionConfig,
        client_cache: Arc<crate::provider::openai::ClientCache>,
    ) -> Result<Self, ServerError> {
        Self::with_hooks(config, Arc::new(NoHooks), client_cache)
    }

    /// [`Service::new`] with the host's editor policy and lifecycle
    /// callbacks, composed as WithNav.
    pub fn with_hooks(
        config: SessionConfig,
        hooks: Arc<dyn SessionHooks>,
        client_cache: Arc<crate::provider::openai::ClientCache>,
    ) -> Result<Self, ServerError> {
        Self::with_composition(
            config,
            hooks,
            crate::agent::host::HostComposition::withnav(),
            client_cache,
        )
    }

    /// [`Service::with_hooks`] for a host that composes its sessions its own way: every
    /// session it creates or resumes, children included, starts its requests with `host`'s
    /// contract and holds no tool outside `host`'s ceiling.
    pub fn with_composition(
        config: SessionConfig,
        hooks: Arc<dyn SessionHooks>,
        host: Arc<crate::agent::host::HostComposition>,
        client_cache: Arc<crate::provider::openai::ClientCache>,
    ) -> Result<Self, ServerError> {
        Self::start_composed(config, hooks, host, client_cache, None, None)
    }

    /// Uses an explicit tool-only MCP scope instead of `config.json`'s MCP servers.
    pub fn with_composition_and_mcp(
        config: SessionConfig,
        hooks: Arc<dyn SessionHooks>,
        host: Arc<crate::agent::host::HostComposition>,
        client_cache: Arc<crate::provider::openai::ClientCache>,
        scope: crate::mcp::config::ToolScope,
    ) -> Result<Self, ServerError> {
        Self::start_composed(config, hooks, host, client_cache, Some(scope), None)
    }

    /// Construct an isolated service from a fixed settings and catalog snapshot. This service
    /// never starts MCP servers from the live settings file. The caller owns transport policy.
    pub fn with_pinned_composition(
        config: SessionConfig,
        hooks: Arc<dyn SessionHooks>,
        host: Arc<crate::agent::host::HostComposition>,
        client_cache: Arc<crate::provider::openai::ClientCache>,
        settings: crate::settings::Settings,
        catalog: crate::provider::config::ModelsConfig,
    ) -> Result<Self, ServerError> {
        let path = config.models_path.clone().unwrap_or_default();
        let snapshot = resolve::PreparationConfig {
            settings,
            catalog,
            path,
        };
        Self::start_composed(config, hooks, host, client_cache, None, Some(snapshot))
    }

    fn start_composed(
        config: SessionConfig,
        hooks: Arc<dyn SessionHooks>,
        host: Arc<crate::agent::host::HostComposition>,
        client_cache: Arc<crate::provider::openai::ClientCache>,
        scope: Option<crate::mcp::config::ToolScope>,
        snapshot: Option<resolve::PreparationConfig>,
    ) -> Result<Self, ServerError> {
        // No fallback: a conversation that cannot be saved is not served.
        let mut history =
            super::store::HistoryStore::open(&config.history_db).map_err(ServerError::History)?;
        let instance = Arc::new(
            super::instance::Instance::acquire(&config.history_db).map_err(ServerError::History)?,
        );
        history.set_owner(instance.id);
        let attachments = match super::attachments::AttachmentStore::open(&config.history_db) {
            Ok(store) => Some(Arc::new(store)),
            Err(error) => {
                tracing::warn!(%error, "image attachments unavailable");
                None
            }
        };
        history
            .recover_children(&instance.directory)
            .map_err(ServerError::History)?;
        let seeded_slots = history
            .active_child_counts()
            .map_err(ServerError::History)?;
        let catalog = crate::provider::catalog::ModelCatalog::new(Some(config.data_dir.clone()));
        let mcp = match scope {
            Some(scope) => crate::mcp::McpManager::start_tool_scope(scope),
            None if snapshot.is_some() => {
                crate::mcp::McpManager::start(&crate::settings::Settings::default())
            }
            None => crate::mcp::McpManager::start(
                &crate::settings::load(&config.config_dir).unwrap_or_default(),
            ),
        };
        let sessions = Arc::new(Mutex::new(HashMap::new()));
        let mcp_bridge = Arc::new(super::mcp::McpBridge::start(&mcp, &sessions));
        let secrets = Arc::new(crate::secrets::SecretStore::open(&config.data_dir));
        Ok(Self {
            memory: Arc::default(),
            mcp,
            secrets,
            mcp_bridge,
            flows: {
                let flows = crate::flows::host::Host::with_profile(
                    config.config_dir.clone(),
                    config.data_dir.clone(),
                    config.models_path.clone(),
                    client_cache.clone(),
                    host.flows.clone(),
                );
                flows.close_decisions(host.only_model.is_some());
                Arc::new(flows)
            },
            _instance: instance,
            sessions,
            config: Arc::new(config),
            history: Arc::new(history),
            attachments,
            hooks,
            folders: Arc::default(),
            host: Arc::new(std::sync::RwLock::new(host)),
            compositions: Arc::default(),
            gates: Arc::default(),
            admission_gate: Arc::new(tokio::sync::Mutex::new(())),
            admission_state: Arc::default(),
            subagent_slots: Arc::new(Mutex::new(seeded_slots)),
            unpublished_children: Arc::default(),
            child_operations: Arc::default(),
            catalog,
            client_cache,
            preparation_snapshot: snapshot.map(Arc::new),
            goal_checks: Arc::default(),
            permission_reviews: Arc::default(),
            #[cfg(test)]
            install_barrier: Arc::default(),
            #[cfg(test)]
            preparation_barrier: Arc::default(),
            #[cfg(test)]
            publish_barrier: Arc::default(),
            test_points: TestPoints::default(),
        })
    }

    /// Takes the lifecycle gate of `id`'s conversation tree. Hold the guard
    /// across the whole of a resume, close or delete; never call a gated
    /// method while holding it.
    pub(super) async fn lifecycle_gate(
        &self,
        id: SessionId,
    ) -> Result<super::gate::LifecycleGuard, ServerError> {
        let root = self.tree_root(id).await?;
        Ok(self.gates.tree(root).await)
    }

    /// The root of `id`'s conversation tree: its live parent, else its stored
    /// parent link (a stopped child), else `id` itself. Children cannot start
    /// children (ADR 0009), so one link is the whole way up; a link never
    /// changes, so the root found here still holds once its gate is taken.
    async fn tree_root(&self, id: SessionId) -> Result<SessionId, ServerError> {
        if let Some(handle) = self.handle(id) {
            return Ok(handle.parent_session_id.unwrap_or(id));
        }
        Ok(self
            .history
            .child_link(id)
            .await
            .map_err(ServerError::History)?
            .map_or(id, |link| link.parent_id))
    }

    /// Fills the command's image references from this session's stored rows, before anything is
    /// sequenced: an unknown or foreign id refuses the whole message.
    async fn resolve_images(&self, command: &mut Command) -> Result<(), ServerError> {
        if !command
            .content
            .iter()
            .any(|block| matches!(block, crate::bus::command::ContentBlock::Image(_)))
        {
            return Ok(());
        }
        let store = self.attachments.clone().ok_or_else(|| {
            ServerError::MalformedBody("image attachments are unavailable".into())
        })?;
        let session = command.session_id.to_string();
        let mut content = std::mem::take(&mut command.content);
        let (content, result) = tokio::task::spawn_blocking(move || {
            let result = super::attachments::resolve_command_images(&store, &session, &mut content);
            (content, result)
        })
        .await
        .map_err(|error| {
            tracing::error!(%error, "image lookup task failed");
            ServerError::AttachmentStore
        })?;
        command.content = content;
        // A store failure carries SQLite text: logged, never sent back as a request error.
        result.map_err(|error| match error {
            super::attachments::AttachmentError::Db(detail) => {
                tracing::error!(%detail, "attachment store failed");
                ServerError::AttachmentStore
            }
            error => ServerError::MalformedBody(error.to_string()),
        })
    }

    /// The image attachment store, `None` when its connection could not be opened.
    pub fn attachments(&self) -> Option<Arc<super::attachments::AttachmentStore>> {
        self.attachments.clone()
    }

    /// The history store.
    pub fn history(&self) -> &super::store::HistoryStore {
        &self.history
    }

    /// The service's model catalogue (context windows and offers, cached per endpoint).
    pub(super) fn model_catalog(&self) -> &crate::provider::catalog::ModelCatalog {
        &self.catalog
    }

    /// Debug-build observation seam for resume and child inheritance tests.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn captain_task_probe(&self, id: SessionId) -> Option<String> {
        let handle = self.handle(id)?;

        handle
            .status
            .captain_task_probe
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// The sessions the registry holds (live or stopping). Client
    /// connects/disconnects never touch the registry: only session creation
    /// inserts and each session occupies one entry, so a connect-then-drop
    /// loop cannot grow it.
    pub fn session_count(&self) -> usize {
        self.lock_sessions().len()
    }

    /// Builds and registers a fresh background session owned by `parent`.
    /// It shares discovery inputs and workspace, but not transcript or root
    /// tools; the caller commits its child link before starting a turn.
    pub async fn create_child_session(
        &self,
        parent: SessionId,
        agent: &str,
        prompt: &str,
    ) -> Result<SessionId, ServerError> {
        self.create_child_with_delivery(parent, agent, prompt, "next_turn")
            .await
    }

    pub async fn create_child_with_delivery(
        &self,
        parent: SessionId,
        agent: &str,
        prompt: &str,
        delivery: &str,
    ) -> Result<SessionId, ServerError> {
        if !matches!(delivery, "next_turn" | "steer" | "interrupt") {
            return Err(ServerError::MalformedBody(
                "invalid child delivery mode".into(),
            ));
        }
        let service = self.clone();
        let (agent, prompt) = (agent.to_string(), prompt.to_string());
        let delivery = delivery.to_string();
        tokio::spawn(async move {
            service
                .admit_child(parent, &agent, &prompt, &delivery)
                .await
        })
        .await
        .map_err(|e| ServerError::History(e.to_string()))?
    }

    async fn child_admission<'a>(
        &'a self,
        cancel: &CancellationToken,
    ) -> Result<tokio::sync::MutexGuard<'a, ()>, ServerError> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ServerError::SessionStopping),
            guard = self.admission_gate.lock() => Ok(guard),
        }
    }

    async fn admit_child(
        &self,
        parent: SessionId,
        agent: &str,
        prompt: &str,
        delivery: &str,
    ) -> Result<SessionId, ServerError> {
        let agent = crate::agent::definitions::canonical_agent_id(agent);
        let parent_handle = self.routable_handle(parent).await?;
        if parent_handle.parent_session_id.is_some() {
            return Err(ServerError::ChildReadOnly);
        }
        let agents = self
            .load_agents(&parent_handle.workspace, parent, false)
            .await;
        let definition = agents
            .get(agent)
            .filter(|d| d.mode.is_subagent())
            .cloned()
            .ok_or_else(|| ServerError::UnknownAgent {
                agent: agent.to_string(),
                available: agents
                    .all()
                    .filter(|d| d.mode.is_subagent())
                    .map(|d| d.id.to_string())
                    .collect::<Vec<_>>()
                    .join(", "),
            })?;
        let settings = crate::settings::load(&self.config.config_dir)
            .map_err(|e| ServerError::SubagentSettings(e.to_string()))?;
        let watchdog_interval = settings
            .subagents_watchdog_interval_secs()
            .map_err(ServerError::SubagentSettings)?;
        let cap = settings
            .subagents_max_concurrent()
            .map_err(ServerError::SubagentSettings)?;
        let _spawn_lock = self.child_admission(&parent_handle.session_cancel).await?;
        let parent_handle = self.routable_handle(parent).await?;
        {
            let mut slots = self
                .subagent_slots
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let current = slots.get(&parent).copied().unwrap_or(0);
            if current >= cap {
                return Err(ServerError::SubagentCapacity { capacity: cap });
            }
            slots.insert(parent, current + 1);
        }
        // Concurrent calls in this process reserve capacity atomically; the
        // persistent active count includes children from other processes.
        let inherited = parent_handle.selected();
        let parent_role = inherited.role.clone();
        let parent_alias = inherited.alias.clone();
        let alias = definition.model.as_deref().unwrap_or(&parent_alias);
        let mut policy = BTreeMap::new();
        policy.insert("read".into(), true);
        for tool in ["grep", "glob", "fetch", "skill"] {
            policy.insert(tool.into(), true);
        }
        let mut allowed = BTreeMap::new();
        // A plan-owned child inherits plan's no-write capability ceiling even
        // when its definition is full-access: the child has no write/edit/bash
        // dispatch path, so it cannot launder writes past the plan parent's
        // restriction.
        // Every tool the registry offers, MCP tools included, under the same
        // child and parent restrictions as the native ones.
        // One detached copy serves both the policy and the child's registry.
        let inherited_mcp = parent_handle.mcp_tools.get();
        for tool in super::actor::admissible_tools(&inherited_mcp) {
            let enabled =
                self.host().permits(&tool) && child_tool_allowed(&tool, &definition, &parent_role);
            policy.insert(tool.clone(), enabled);
            allowed.insert(tool, enabled);
        }
        let incarnation = parent_handle.incarnation;
        drop(_spawn_lock);
        let reservation = ChildReservation {
            slots: self.subagent_slots.clone(),
            parent,
            committed: false,
        };
        let prepared = self
            .prepare_session_kind(
                &parent_handle.workspace,
                Some(alias),
                false,
                Some(agent),
                None,
                &parent_handle.workspace,
                &VariantChoice::Default,
                Some((
                    allowed,
                    definition.access == crate::agent::definitions::AgentAccess::ReadOnly
                        || parent_role.access == crate::agent::definitions::AgentAccess::ReadOnly,
                    self.history
                        .latest_captain_message(parent)
                        .await
                        .map_err(ServerError::History)?,
                    inherited
                        .execution
                        .as_ref()
                        .map(|execution| execution.scratch_choice.clone())
                        .unwrap_or_default(),
                    inherited
                        .execution
                        .as_ref()
                        .is_some_and(|execution| execution.yolo),
                    inherited_mcp,
                )),
                Some(parent),
                Some(inherited),
            )
            .await;
        let prepared = prepared?;
        self.test_points.park(ParkPoint::ChildPreparation).await;
        let _admission = self.child_admission(&parent_handle.session_cancel).await?;
        let current = self.routable_handle(parent).await?;
        if current.incarnation != incarnation || current.session_cancel.is_cancelled() {
            return Err(ServerError::SessionStopping);
        }
        let publication = CancellationToken::new();
        {
            let mut pending = current
                .publications
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pending.retain(|token| !token.is_cancelled());
            pending.push(publication.clone());
        }
        let _publication = Publication(publication);
        let child = prepared.session_id;
        let done = CancellationToken::new();
        self.child_operations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(child, done.clone());
        let _child_operation = ChildOperation {
            child,
            operations: self.child_operations.clone(),
            done,
        };
        drop(_admission);
        self.test_points.park(ParkPoint::ChildPublication).await;
        if parent_handle.session_cancel.is_cancelled() {
            return Err(ServerError::SessionStopping);
        }
        let child = prepared.session_id;
        self.unpublished_children
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(child);
        if let Err(error) = self.store_prepared(&prepared).await {
            self.unpublished_children
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&child);
            return Err(error);
        }
        let frozen = serde_json::to_string(&policy).unwrap_or_else(|_| "{}".into());
        let mut spawned_payload = serde_json::to_value(crate::bus::event::SubagentSpawned {
            parent_session_id: parent,
            child_session_id: child,
            agent: agent.to_string(),
            goal: crate::tools::bound_output(prompt, 1024).0,
            tool_call_id: "server".into(),
        })
        .map_err(|e| ServerError::History(e.to_string()))?;
        spawned_payload["delivery"] = serde_json::json!(delivery);
        let history = self.history.clone();
        let agent = agent.to_string();
        let goal = prompt.to_string();
        let cancel = parent_handle.session_cancel.clone();
        let test_points = self.test_points.clone();
        if let Err(error) = parent_handle
            .sequencer
            .commit_acked(
                Candidate::new(EventKind::SubagentSpawned, spawned_payload.clone()),
                Box::new(move |envelope| {
                    Box::pin(async move {
                        if cancel.is_cancelled() {
                            return Err("parent cancelled before child commit".into());
                        }
                        test_points.park(ParkPoint::ChildCommit).await;
                        history
                            .create_child_link(child, agent, goal, frozen, cap, envelope)
                            .await
                    })
                }),
            )
            .await
        {
            self.history
                .delete(child)
                .await
                .map_err(ServerError::History)?;
            self.unpublished_children
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&child);
            return Err(ServerError::History(error));
        }
        let mut reservation = reservation;
        reservation.committed = true;
        self.test_points.park(ParkPoint::ChildRegistration).await;
        let start = async {
            if self.test_points.child_start_publication_failure() {
                return Err(ServerError::History(
                    "injected child publication failure".into(),
                ));
            }
            // A bypass change waits here, so the child either reads the value
            // after it or is registered before it and is given it.
            let _bypass_gate = parent_handle.status.bypass_gate.lock().await;
            self.publish_session(prepared).await?;
            if parent_handle.session_cancel.is_cancelled() {
                return Err(ServerError::SessionStopping);
            }
            self.test_points.park(ParkPoint::ChildBypass).await;
            if let Some(handle) = self.handle(child) {
                handle
                    .sequencer
                    .publish_acked(Candidate::new(EventKind::SubagentSpawned, spawned_payload))
                    .await
                    .map_err(|e| ServerError::History(e.to_string()))?;
                let inherited = parent_handle
                    .status
                    .bypass
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .enabled;
                if inherited {
                    self.set_bypass_of(
                        child,
                        &handle,
                        true,
                        runtime::bypass::BypassOrigin::Parent(parent),
                    )
                    .await?;
                }
                if self.test_points.take_child_start_failure() == Some(false) {
                    return Err(ServerError::History("injected child start failure".into()));
                }
                accept(&handle, Command::child_prompt(child, prompt.to_string())).await?;
            } else {
                return Err(ServerError::SessionStopping);
            }
            Ok(())
        }
        .await;
        if let Err(error) = start {
            if let Some(handle) = self.mark_stopping(child) {
                self.test_points.park(ParkPoint::ChildCleanup).await;
                self.fence_and_remove(child, handle, "child start failed")
                    .await;
            }
            self.finish_child(
                parent,
                child,
                "failed",
                Some(error.to_string()),
                String::new(),
            )
            .await?;
            self.unpublished_children
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&child);
            return Err(error);
        }
        self.unpublished_children
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&child);
        self.start_child_watchdog(child, watchdog_interval);
        Ok(child)
    }

    pub async fn child_metadata(
        &self,
        id: SessionId,
    ) -> Result<Option<super::store::ChildLink>, ServerError> {
        self.history
            .child_link(id)
            .await
            .map_err(ServerError::History)
    }

    pub(super) async fn finish_child(
        &self,
        parent: SessionId,
        child: SessionId,
        status: &str,
        reason: Option<String>,
        result: String,
    ) -> Result<(), ServerError> {
        self.record_child_end(parent, child, status, reason, result)
            .await?;
        self.wake_for_completions(parent, child).await
    }

    /// Stores how a child ended and announces it on its parent's stream.
    pub(super) async fn record_child_end(
        &self,
        parent: SessionId,
        child: SessionId,
        status: &str,
        reason: Option<String>,
        result: String,
    ) -> Result<(), ServerError> {
        if self
            .history
            .finish_child_link(child, status.to_string(), reason, result)
            .await
            .map_err(ServerError::History)?
            .is_some()
        {
            self.release_child_slot(parent);
        }
        self.drain_completions(parent).await;
        Ok(())
    }

    async fn wake_for_completions(
        &self,
        parent: SessionId,
        child: SessionId,
    ) -> Result<(), ServerError> {
        if let Some(owner) = self.handle(parent)
            && owner.lifecycle == Lifecycle::Active
        {
            let notices = self
                .history
                .unconsumed_completions(parent)
                .await
                .map_err(ServerError::History)?;
            let mode = notices
                .iter()
                .map(|(_, p, _)| p["delivery"].as_str().unwrap_or("next_turn"))
                .find(|m| *m == "interrupt")
                .or_else(|| {
                    notices
                        .iter()
                        .map(|(_, p, _)| p["delivery"].as_str().unwrap_or("next_turn"))
                        .find(|m| *m == "steer")
                })
                .unwrap_or("next_turn");
            let notice = notices
                .iter()
                .find(|(_, p, _)| p["delivery"] == mode)
                .map(|(id, _, _)| *id)
                .unwrap_or(child);
            owner.status.wake_delivery_mode(mode, notice);
        }
        Ok(())
    }

    pub(crate) async fn drain_completions(&self, parent: SessionId) {
        let Some(owner) = self.handle(parent) else {
            return;
        };
        let pending = match self.history.pending_completions(parent).await {
            Ok(pending) => pending,
            Err(error) => {
                tracing::error!(%error, "completion outbox read failed");
                return;
            }
        };
        for (child, payload) in pending {
            let kind = if matches!(payload["notice_kind"].as_str(), Some("watchdog" | "budget")) {
                EventKind::SubagentWatchdog
            } else {
                EventKind::SubagentDone
            };
            let history = self.history.clone();
            if let Err(error) = owner
                .sequencer
                .commit_acked(
                    Candidate::new(kind, payload),
                    Box::new(move |envelope| {
                        Box::pin(async move { history.deliver_completion(child, envelope).await })
                    }),
                )
                .await
                && error != "completion already delivered"
            {
                tracing::debug!(%error, "completion retained for parent resume");
                break;
            }
        }
    }

    fn release_child_slot(&self, parent: SessionId) {
        let mut slots = self
            .subagent_slots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(count) = slots.get_mut(&parent) {
            *count = count.saturating_sub(1);
        }
    }

    /// The tool names a live session's next request offers its model, in request order:
    /// `Some(vec![])` when it offers none, `None` when the session is not running (stopped,
    /// stopping or unknown). Never resumes a session. Informational only: what runs is
    /// decided at each call.
    pub fn advertised_tools(&self, id: SessionId) -> Option<Vec<String>> {
        let handle = self.handle(id)?;
        (handle.lifecycle == Lifecycle::Active).then(|| {
            let host = self.host();
            let role = handle.status.selection.current();
            let session = id.to_string();
            handle
                .status
                .offer()
                .into_iter()
                .filter(|tool| {
                    host.offers(&crate::agent::host::GateQuery {
                        session: &session,
                        agent: Some(role.id.as_str()),
                        point: crate::agent::host::GatePoint::Offer,
                        call_id: None,
                        tool,
                        args: &serde_json::Value::Null,
                        target: None,
                    })
                })
                .collect()
        })
    }

    /// A clone of the session's handle, for routing without holding the
    /// lock. `None` for a closed or unknown id.
    pub(crate) fn handle(&self, id: SessionId) -> Option<SessionHandle> {
        self.lock_sessions().get(&id).cloned()
    }

    /// A clone of the handle, gated on the lifecycle:
    /// `Err(SessionStopping)` (409) for a Stopping session,
    /// `Err(ResumeRequired)` (409) for a stopped conversation (stored only),
    /// `Err(SessionNotFound)` (404) for an unknown or deleted id. No lock is
    /// held past the lookup — the caller awaits only on the clone.
    pub async fn routable_handle(&self, id: SessionId) -> Result<SessionHandle, ServerError> {
        self.ensure_not_archived(id).await?;
        match self.handle(id) {
            Some(handle) if handle.lifecycle == Lifecycle::Active => {
                return Ok(handle);
            }
            Some(_) => return Err(ServerError::SessionStopping),
            None => {}
        }
        let stored = self
            .history
            .exists(id)
            .await
            .map_err(ServerError::History)?;
        Err(if stored {
            ServerError::ResumeRequired
        } else {
            ServerError::SessionNotFound(id.to_string())
        })
    }

    /// The session an answer to a permission request goes to. Where questions are kept, a
    /// request waits in a conversation that no longer runs too: it is resumed first.
    pub async fn answering_handle(&self, id: SessionId) -> Result<SessionHandle, ServerError> {
        match self.routable_handle(id).await {
            Err(ServerError::ResumeRequired) if self.host().keeps_questions => {
                let meta = self.history.meta(id).await.map_err(ServerError::History)?;
                let meta = meta.ok_or_else(|| ServerError::SessionNotFound(id.to_string()))?;
                self.create_or_resume_session(Path::new(&meta.workspace), None, false, Some(id))
                    .await?;
                self.routable_handle(id).await
            }
            handle => handle,
        }
    }

    /// Refuses an archived conversation with [`ServerError::SessionArchived`]. Shared by
    /// the message route and the attachment-upload route, so both shape the refusal
    /// identically; a stopped conversation is not archived and passes.
    pub async fn ensure_not_archived(&self, id: SessionId) -> Result<(), ServerError> {
        if let Some(reason) = self
            .history
            .meta(id)
            .await
            .map_err(ServerError::History)?
            .and_then(|meta| meta.resume_disabled_reason)
        {
            return Err(ServerError::SessionArchived {
                session: id.to_string(),
                reason,
            });
        }
        Ok(())
    }

    /// Explicitly archive an offline conversation. Any retained runtime (including
    /// stopping) is refused; stop it completely before marking its history.
    pub async fn mark_archive(&self, id: SessionId, reason: &str) -> Result<(), ServerError> {
        let _lifecycle = self.lifecycle_gate(id).await?;
        let _admission = self.admission_gate.lock().await;
        if self.handle(id).is_some()
            || self
                .child_operations
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains_key(&id)
        {
            return Err(ServerError::MalformedBody(
                "archive marking requires an offline session with no retained runtime".into(),
            ));
        }
        self.history
            .mark_archive(id, reason)
            .await
            .map_err(ServerError::History)
    }

    /// Accepts one command into its session: the session must be live and
    /// active, the target the root agent and the content text-only. The
    /// caller names the source actor. `message.received` is sequenced before
    /// the command reaches the inbox, and only for an accepted command.
    pub async fn send(&self, mut command: Command) -> Result<MessageAccepted, ServerError> {
        // Routing first: a closed session answers `ResumeRequired` whether or not the server is
        // shutting down. The ticket is taken right after, before anything is enqueued.
        let handle = self.routable_handle(command.session_id).await?;
        let _ticket = self.admit_work()?;
        if handle.parent_session_id.is_some() {
            return Err(ServerError::ChildReadOnly);
        }
        command.validate_content()?;
        if command
            .content
            .iter()
            .any(|block| matches!(block, crate::bus::command::ContentBlock::LoadedSkill { .. }))
        {
            return Err(ServerError::MalformedBody(
                "loaded skill content is server-only".into(),
            ));
        }
        self.resolve_images(&mut command).await?;
        let names: Vec<_> = command
            .content
            .iter()
            .filter_map(|block| match block {
                crate::bus::command::ContentBlock::Skill { name } => Some(name.clone()),
                _ => None,
            })
            .collect();
        if names.len() > 1 {
            return Err(ServerError::MalformedBody(
                "select one skill per message".into(),
            ));
        }
        if let Some(name) = names.first() {
            let agent = handle.status.selection.current();
            if !command.from_captain() || self.skill_refusal(&handle).is_some() {
                return Err(ServerError::MalformedBody(
                    "this agent cannot use the skill tool".into(),
                ));
            }
            // The host refuses the selection before any skill content is read; its reason is
            // the host's text, so the conversation's secrets are hidden in it.
            if let Some(mut message) = self.host().refusal(&crate::agent::host::GateQuery {
                session: &command.session_id.to_string(),
                agent: Some(agent.id.as_str()),
                point: crate::agent::host::GatePoint::SkillLookup,
                call_id: None,
                tool: "skill",
                args: &serde_json::json!({ "name": name }),
                target: None,
            }) {
                self.secret_access(self.secret_owner(command.session_id)?, &handle.workspace)
                    .redact_in_place(&mut message);
                return Err(ServerError::MalformedBody(message));
            }
            self.test_points.park(ParkPoint::SkillLoading).await;
            let skills = handle.skills.clone();
            let skill_name = name.clone();
            let snapshot = tokio::task::spawn_blocking(move || skills.snapshot(&skill_name))
                .await
                .map_err(|e| ServerError::MalformedBody(e.to_string()))?
                .map_err(ServerError::MalformedBody)?;
            for block in &mut command.content {
                if matches!(block, crate::bus::command::ContentBlock::Skill { .. }) {
                    *block = crate::bus::command::ContentBlock::LoadedSkill {
                        name: name.clone(),
                        content: snapshot.id.clone(),
                    };
                }
            }
        }
        // A value the Captain pasted into the chat is hidden like any other occurrence.
        let secrets = self.secret_access(self.secret_owner(command.session_id)?, &handle.workspace);
        for block in &mut command.content {
            if let crate::bus::command::ContentBlock::Text { text } = block {
                secrets.redact_in_place(text);
            }
        }
        accept(&handle, command).await
    }

    /// Why this conversation cannot select a skill, or `None` when the agent's
    /// tool policy and the host both allow the skill tool. The listing and the
    /// send check share it so an offered skill is never refused on selection.
    fn skill_refusal(&self, handle: &SessionHandle) -> Option<String> {
        let agent = handle.status.selection.current();
        let allowed = agent.tools.get("skill") != Some(&false) && self.host().permits("skill");
        (!allowed).then(|| "this agent cannot use the skill tool".into())
    }

    /// Lists only the session snapshot's catalog-visible skills and current tool policy.
    pub async fn skills(&self, id: SessionId) -> Result<SkillsBody, ServerError> {
        let handle = self.routable_handle(id).await?;
        let disabled_reason = self.skill_refusal(&handle);
        Ok(SkillsBody {
            skills: if disabled_reason.is_none() {
                handle
                    .skills
                    .listed()
                    .into_iter()
                    .map(|skill| SkillEntry {
                        name: skill.name.clone(),
                        description: skill
                            .description
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" "),
                    })
                    .collect()
            } else {
                vec![]
            },
            disabled_reason,
        })
    }

    pub async fn continue_child(
        &self,
        parent: SessionId,
        child: SessionId,
    ) -> Result<(), ServerError> {
        self.continue_child_with_token(parent, child, None).await
    }

    pub async fn continue_child_with_token(
        &self,
        parent: SessionId,
        child: SessionId,
        token: Option<runtime::PauseToken>,
    ) -> Result<(), ServerError> {
        let owner = self.routable_handle(parent).await?;
        if owner.parent_session_id.is_some() {
            return Err(ServerError::ChildReadOnly);
        }
        let handle = self.routable_handle(child).await?;
        if handle.parent_session_id != Some(parent)
            && !(parent == child && handle.parent_session_id.is_none())
        {
            return Err(ServerError::ChildReadOnly);
        }
        if handle.status.pending_permission().is_some() || handle.status.selection.ask_pending() {
            return Err(ServerError::ChildNotParked);
        }
        if handle
            .status
            .awaiting_fresh_captain
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(ServerError::ChildNotParked);
        }
        if parent == child && handle.status.watchdog.root_hold().is_some() {
            let token = token.ok_or(ServerError::ChildNotParked)?;
            if !handle.status.watchdog.resolve_root(token, || {
                runtime::publish_pause_resolution(&handle.sequencer, token, "continued");
                handle.status.wake_continue();
            }) {
                return Err(ServerError::ChildNotParked);
            }
            return Ok(());
        }
        if token.is_some() {
            return Err(ServerError::ChildNotParked);
        }
        if !handle.status.watchdog.resume() && !handle.status.continue_budget() {
            return Err(ServerError::ChildNotParked);
        }
        Ok(())
    }

    pub async fn steer_child(
        &self,
        parent: SessionId,
        child: SessionId,
        message: &str,
        interrupt: bool,
    ) -> Result<(), ServerError> {
        let owner = self.routable_handle(parent).await?;
        if owner.parent_session_id.is_some() {
            return Err(ServerError::ChildReadOnly);
        }
        let handle = self.routable_handle(child).await?;
        if handle.parent_session_id != Some(parent) {
            return Err(ServerError::ChildReadOnly);
        }
        let link = self
            .child_metadata(child)
            .await?
            .ok_or_else(|| ServerError::SessionNotFound(child.to_string()))?;
        if !matches!(link.status.as_str(), "running" | "starting") {
            return Err(ServerError::ChildNotParked);
        }
        if message.trim().is_empty() || message.len() > 16 * 1024 {
            return Err(ServerError::MalformedBody(
                "steering message must be nonempty and at most 16 KiB".into(),
            ));
        }
        // The steering text is the parent's, not the Captain's: only the
        // parent's current Captain messages are refreshed.
        let captain = owner
            .status
            .captain_messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        *handle
            .status
            .parent_captain
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(captain);
        if !handle.status.steer(message.to_string(), interrupt) {
            return Err(ServerError::ChildNotParked);
        }
        Ok(())
    }

    /// The permission requests of a stored session that never got a
    /// `permission.resolved`: `(request id, tool call id, payload)`, oldest first.
    async fn unresolved_permissions(
        &self,
        id: SessionId,
    ) -> Result<Vec<(Ulid, String, serde_json::Value)>, ServerError> {
        use crate::bus::event::{PermissionRequested, PermissionResolved};
        let events = self
            .history
            .permission_events(id)
            .await
            .map_err(ServerError::History)?;
        let mut open: Vec<(Ulid, String, serde_json::Value)> = Vec::new();
        for envelope in events {
            if envelope.kind == EventKind::PermissionRequested.as_str() {
                if let Ok(request) =
                    serde_json::from_value::<PermissionRequested>(envelope.payload.clone())
                    && request.child_session_id.is_none()
                {
                    open.push((request.request_id, request.tool_call_id, envelope.payload));
                }
            } else if let Ok(done) = serde_json::from_value::<PermissionResolved>(envelope.payload)
            {
                open.retain(|(request_id, ..)| *request_id != done.request_id);
            }
        }
        Ok(open)
    }

    /// Answers the permission request `request_id` of a live session with
    /// `decision`. The request must be the one the session waits on:
    /// [`ServerError::PermissionStale`] for one that was answered, cancelled,
    /// expired or never existed. Returns once the runtime accepted the
    /// decision; the resumed turn then runs on its own and reports on the
    /// session stream (`permission.resolved`, then the turn's events).
    pub async fn answer_permission(
        &self,
        session_id: SessionId,
        request_id: Ulid,
        decision: crate::agent::permissions::PermissionDecision,
    ) -> Result<(), ServerError> {
        match self
            .answer_permission_bound(
                session_id,
                request_id,
                CaptainAnswer::Decide(decision),
                None,
                None,
            )
            .await?
        {
            AnswerOutcome::AlreadyStarted => Err(ServerError::PermissionStale),
            AnswerOutcome::Accepted | AnswerOutcome::Held => Ok(()),
        }
    }

    /// [`Self::answer_permission`] for the Captain's route: the answer may name the call digest
    /// and the turn it was given for (another one is [`ServerError::PermissionStale`]), and it
    /// may be "Hold for me", which stops the parallel review and keeps the card. An answer that
    /// comes after the review already allowed the call is [`AnswerOutcome::AlreadyStarted`]:
    /// the call runs, and nothing says it was undone.
    pub async fn answer_permission_bound(
        &self,
        session_id: SessionId,
        request_id: Ulid,
        answer: CaptainAnswer,
        call_digest: Option<String>,
        turn_id: Option<Ulid>,
    ) -> Result<AnswerOutcome, ServerError> {
        if let CaptainAnswer::Decide(decision) = &answer {
            decision
                .validate_message()
                .map_err(|message| ServerError::MalformedBody(message.into()))?;
        }
        let handle = self.answering_handle(session_id).await?;
        if handle.parent_session_id.is_some() {
            return Err(ServerError::ChildReadOnly);
        }
        // Claimed at admission: a second answer for the same request is
        let (owned, foreign) = {
            let sessions = self.lock_sessions();
            let mut owned = None;
            let mut foreign = false;
            for child in sessions.values() {
                if child.parent_session_id.is_some()
                    && child.status.pending_permission() == Some(request_id)
                {
                    foreign = true;
                    if child.parent_session_id == Some(session_id)
                        && child.lifecycle == Lifecycle::Active
                    {
                        owned = Some(child.clone());
                        break;
                    }
                }
            }
            (owned, foreign)
        };
        let handle = if handle.status.pending_permission() == Some(request_id) {
            handle
        } else if let Some(child) = owned {
            child
        } else {
            return Err(if foreign {
                ServerError::ChildReadOnly
            } else {
                ServerError::PermissionStale
            });
        };
        if !handle
            .status
            .permission_binding_matches(request_id, call_digest.as_deref(), turn_id)
        {
            return Err(ServerError::PermissionStale);
        }
        let decision = match answer {
            CaptainAnswer::Hold => {
                let reviewed = handle
                    .status
                    .waiting_request()
                    .filter(|waiting| waiting.request_id == request_id);
                return match handle.status.hold_permission(request_id) {
                    runtime::HoldOutcome::Held => {
                        if let Some(waiting) = reviewed.filter(|w| w.review_state.is_some()) {
                            super::permission_review::publish_held(
                                &handle.sequencer,
                                request_id,
                                waiting.tool_call_id,
                                None,
                            );
                        }
                        Ok(AnswerOutcome::Held)
                    }
                    runtime::HoldOutcome::AlreadyStarted => Ok(AnswerOutcome::AlreadyStarted),
                    runtime::HoldOutcome::Stale => Err(ServerError::PermissionStale),
                };
            }
            CaptainAnswer::Decide(decision) => decision,
        };
        // refused at once, not after the resumed turn.
        if !handle.status.claim_permission(request_id) {
            return match handle.status.permission_claimed_by(request_id) {
                Some(crate::agent::permissions::PermissionOrigin::Metacognition) => {
                    Ok(AnswerOutcome::AlreadyStarted)
                }
                _ => Err(ServerError::PermissionStale),
            };
        }
        let (reply, accepted) = tokio::sync::oneshot::channel();
        if handle
            .permissions
            .try_send(crate::bus::inbox::PermissionAnswer {
                origin: crate::agent::permissions::PermissionOrigin::Captain,
                request_id,
                decision,
                reply,
            })
            .is_err()
        {
            handle.status.release_permission(request_id);
            return Err(ServerError::PermissionStale);
        }
        match accepted.await {
            Ok(Ok(())) => Ok(AnswerOutcome::Accepted),
            Ok(Err(_)) => {
                handle.status.release_permission(request_id);
                Err(ServerError::PermissionStale)
            }
            // The runtime ended before it read the decision.
            Err(_) => Err(ServerError::SessionStopping),
        }
    }

    /// Creates a session: resolves models.json + the key and the context
    /// window (no chat call: the actor is built but not run until a message
    /// arrives; the provider's model list is read only when the alias has no
    /// window of its own),
    /// mints tokens, spawns the sequencer FIRST, publishes `session.start`
    /// (seq 0), THEN spawns the runtime task, and registers the handle.
    pub async fn create_session(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
    ) -> Result<SessionId, ServerError> {
        self.create_session_as(workspace, model, editor, None).await
    }

    /// [`create_session`](Self::create_session) running as the primary agent
    /// `agent` (`build` when `None`).
    pub async fn create_session_as(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
        agent: Option<&str>,
    ) -> Result<SessionId, ServerError> {
        self.create_session_with(workspace, model, editor, VariantChoice::Default, agent)
            .await
    }

    /// [`create_session`] with the variant to start on: the alias default,
    /// none, or a variant the alias offers (anything else is an error). The
    /// variant is saved with the session.
    pub async fn create_session_with_variant(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
        variant: VariantChoice,
    ) -> Result<SessionId, ServerError> {
        self.create_session_with(workspace, model, editor, variant, None)
            .await
    }

    /// [`create_session_with_variant`](Self::create_session_with_variant)
    /// running as the primary agent `agent` (`build` when `None`).
    pub async fn create_session_with(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
        variant: VariantChoice,
        agent: Option<&str>,
    ) -> Result<SessionId, ServerError> {
        let id = self
            .spawn_session(workspace, model, editor, agent, None, workspace, &variant)
            .await?;
        let workspace = self.handle(id).map(|handle| handle.workspace);
        if let Some(workspace) = workspace {
            self.initialize_memory_project(id, &workspace).await;
        }
        Ok(id)
    }

    /// [`create_session`] with an optional `resume` id (the POST
    /// `/v1/sessions` `{"resume": "<id>"}` path):
    /// - live + active → the SAME id, no rebuild;
    /// - stopped, or only stored → rebuilt from the store under the SAME id
    ///   with its stored model and editor context: the sequencer continues at
    ///   `last_seq + 1`, NO new `session.start`, the actor's transcript
    ///   restored from the snapshot (a subscriber replays the past
    ///   conversation from the store);
    /// - unknown id → [`ServerError::SessionNotFound`].
    ///
    /// Returns the id and whether the session was resumed.
    pub async fn create_or_resume_session(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
        resume: Option<SessionId>,
    ) -> Result<(SessionId, bool), ServerError> {
        self.create_or_resume_session_as(workspace, model, editor, None, resume)
            .await
    }

    /// [`create_or_resume_session`](Self::create_or_resume_session) with the
    /// primary agent a NEW session runs as. A resumed session keeps the agent
    /// it was stored with: `agent` is ignored for it.
    pub async fn create_or_resume_session_as(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
        agent: Option<&str>,
        resume: Option<SessionId>,
    ) -> Result<(SessionId, bool), ServerError> {
        if let Some(id) = resume {
            if self
                .history
                .child_link(id)
                .await
                .map_err(ServerError::History)?
                .is_some()
            {
                return Err(ServerError::ChildReadOnly);
            }
            // A resume waits for any stop or delete of this id to finish,
            // and holds the gate until the new runtime is registered.
            let _gate = self.lifecycle_gate(id).await?;
            if let Some(reason) = self
                .history
                .meta(id)
                .await
                .map_err(ServerError::History)?
                .and_then(|meta| meta.resume_disabled_reason)
            {
                return Err(ServerError::SessionArchived {
                    session: id.to_string(),
                    reason,
                });
            }
            // Live + active: the conversation never left.
            if self
                .handle(id)
                .is_some_and(|handle| handle.lifecycle == Lifecycle::Active)
            {
                return Ok((id, true));
            }
            // Stopped, or only on disk: rebuild under the same id from the
            // stored row. Store-first ordering makes the closing session's last
            // events (`session.end` included) durable before the fence, so the
            // load below already sees the full stored sequence.
            let store = &self.history;
            let Some((meta, transcript, compaction)) = store
                .load_for_resume(id)
                .await
                .map_err(ServerError::History)?
            else {
                return Err(ServerError::SessionNotFound(id.to_string()));
            };
            let loaded = ResumedSession {
                meta,
                transcript,
                compaction,
            };
            self.spawn_session(
                workspace,
                None,
                false,
                None,
                Some(loaded),
                workspace,
                &VariantChoice::Default,
            )
            .await?;
            return Ok((id, true));
        }
        let id = self
            .create_session_with(workspace, model, editor, VariantChoice::Default, agent)
            .await?;
        Ok((id, false))
    }

    /// The session's context snapshot: the estimate of its next request by
    /// category, the budget, and the provider's count for the last one. The
    /// same value the last `context.updated` carried.
    pub async fn context(&self, id: SessionId) -> Result<ContextSnapshot, ServerError> {
        let handle = self.routable_handle(id).await?;
        // Read under the selection lock: a switch installs the gauge together
        // with the selection.
        let _selection = handle.lock_selected();
        handle
            .status
            .context_snapshot()
            .ok_or_else(|| ServerError::SessionNotFound(id.to_string()))
    }

    /// The frozen `GET /v1/sessions/:id` summary. Unknown id is a structured
    /// 404; a stored conversation with no registry entry answers "stopped"
    /// at its stored `last_seq`. `current_seq` = last EMITTED seq: for a
    /// live session it is the sequencer head minus one.
    pub async fn session_summary(&self, id: SessionId) -> Result<SessionMetadata, ServerError> {
        let stored = self
            .history
            .meta_with_child_link(id)
            .await
            .map_err(ServerError::History)?;
        self.summary_of(id, stored).await
    }

    /// The summary of `id` from its stored row (metadata and child link, read
    /// by the caller) overlaid with its live handle when one exists. Reads
    /// nothing from the store, so a list builds every row's summary from its
    /// one list read.
    pub(crate) async fn summary_of(
        &self,
        id: SessionId,
        stored: Option<(StoredSession, Option<ChildLink>)>,
    ) -> Result<SessionMetadata, ServerError> {
        // Clone out of the guard; the head query below is a plain sequencer
        // round-trip (the manager reads no events).
        let Some(handle) = self.handle(id) else {
            let (meta, child_link) =
                stored.ok_or_else(|| ServerError::SessionNotFound(id.to_string()))?;
            return Self::stored_summary(id, meta, child_link);
        };
        let current_seq = handle
            .sequencer
            .current_seq()
            .await
            .map(|next| next.saturating_sub(1))
            .unwrap_or(0);
        let selected = handle.selected();
        let identity = selected.identity();
        let (metadata, child_link) = stored.map_or((None, None), |(meta, link)| (Some(meta), link));
        let editor = metadata.as_ref().is_some_and(|meta| meta.editor);
        let resume_disabled_reason = metadata.and_then(|meta| meta.resume_disabled_reason);
        let bypass = *handle
            .status
            .bypass
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        Ok(SessionMetadata {
            permissions_unavailable: handle.status.permissions_unavailable.clone(),
            yolo: selected
                .execution
                .as_ref()
                .is_some_and(|execution| execution.yolo),
            bypass: bypass.enabled,
            bypass_seq: bypass.seq,
            incarnation: Some(handle.incarnation.to_string()),
            editor,
            read_only: resume_disabled_reason.is_some(),
            session_id: id.to_string(),
            actor_state: handle.actor_state().to_string(),
            workspace: handle.workspace.display().to_string(),
            variant: selected.variant_name(),
            model: identity.model,
            agent: Some(selected.agent),
            gateway: identity.gateway,
            upstream_id: identity.upstream_id,
            source: identity.source,
            variant_source: identity.variant_source,
            current_seq,
            parent_session_id: handle.parent_session_id.map(|id| id.to_string()),
            child_status: if handle.parent_session_id.is_some() {
                child_link.map(|link| link.status)
            } else {
                None
            },
            promptable: handle.parent_session_id.is_none() && resume_disabled_reason.is_none(),
            resume_disabled_reason,
        })
    }

    /// The summary of a conversation that only the store holds (stopped, or
    /// from before a restart): stopped at its stored `last_seq`.
    fn stored_summary(
        id: SessionId,
        meta: StoredSession,
        child_link: Option<ChildLink>,
    ) -> Result<SessionMetadata, ServerError> {
        let agent = meta
            .primary_agent
            .as_deref()
            .unwrap_or(crate::agent::definitions::BUILD);
        let resolution = meta
            .model_resolution
            .as_deref()
            .map(crate::provider::catalog::ModelResolution::from_saved)
            .transpose()
            .map_err(|_| ServerError::MalformedBody("saved selection unavailable".into()))?;
        let identity = selection_identity(
            agent,
            &meta.model,
            resolution.as_ref(),
            meta.variant.clone(),
            meta.provenance.as_ref(),
        );
        Ok(SessionMetadata {
            yolo: false,
            permissions_unavailable: None,
            bypass: false,
            bypass_seq: meta.last_seq,
            incarnation: None,
            editor: meta.editor,
            read_only: meta.resume_disabled_reason.is_some(),
            session_id: id.to_string(),
            actor_state: "stopped".to_string(),
            workspace: meta.workspace,
            model: identity.model,
            gateway: identity.gateway,
            upstream_id: identity.upstream_id,
            source: identity.source,
            variant_source: identity.variant_source,
            agent: Some(
                meta.primary_agent
                    .unwrap_or_else(|| AgentId::build().to_string()),
            ),
            variant: meta.variant,
            current_seq: meta.last_seq,
            parent_session_id: child_link.as_ref().map(|link| link.parent_id.to_string()),
            promptable: child_link.is_none() && meta.resume_disabled_reason.is_none(),
            child_status: child_link.map(|link| link.status),
            resume_disabled_reason: meta.resume_disabled_reason,
        })
    }

    /// Cancels the work of the message `command` in `id`: its running turn, or what that turn
    /// waits for, its child agents' requests included; a queued message is withdrawn. The
    /// session, its streams, its secrets and its bypass stay.
    pub async fn cancel_turn(
        &self,
        id: SessionId,
        command: Ulid,
    ) -> Result<runtime::CancelOutcome, ServerError> {
        let handle = self.routable_handle(id).await?;
        if handle.parent_session_id.is_some() {
            return Err(ServerError::ChildReadOnly);
        }
        let outcome = handle.status.cancel_turn(command).await;
        let (outcome, since) = outcome.ok_or(ServerError::SessionStopping)?;
        if outcome == runtime::CancelOutcome::Cancelled {
            let waiting: Vec<SessionId> = self
                .lock_sessions()
                .iter()
                .filter(|(child, handle)| {
                    handle.parent_session_id == Some(id)
                        && child.timestamp_ms() >= since.timestamp_ms()
                        && handle.status.pending_permission().is_some()
                })
                .map(|(child, _)| *child)
                .collect();
            // A child's whole prompt is its task's: stopping the child settles its request.
            for child in waiting {
                if let Err(error) = self.close_session_waking(child, false).await {
                    tracing::warn!(session_id = %child, %error, "stopping a cancelled turn's child");
                }
            }
        }
        Ok(outcome)
    }

    /// Sets the bypass of a root session, then of each of its live children,
    /// under the root's bypass gate. A child that ended meanwhile is skipped;
    /// any other child failure is reported after the rest were tried.
    pub async fn set_bypass(
        &self,
        id: SessionId,
        enabled: bool,
        origin: runtime::bypass::BypassOrigin,
    ) -> Result<runtime::bypass::BypassReply, ServerError> {
        let handle = self.routable_handle(id).await?;
        if handle.parent_session_id.is_some() {
            return Err(ServerError::ChildReadOnly);
        }
        // A host that checks every action never lets bypass answer for it; turning it off
        // stays allowed.
        if enabled && self.host().gate.is_some() {
            return Err(ServerError::PermissionSkipRefused { mode: "bypass" });
        }
        let _gate = handle.status.bypass_gate.lock().await;
        let reply = self.set_bypass_of(id, &handle, enabled, origin).await?;
        let children: Vec<(SessionId, SessionHandle)> = self
            .lock_sessions()
            .iter()
            .filter(|(_, child)| {
                child.parent_session_id == Some(id) && child.lifecycle == Lifecycle::Active
            })
            .map(|(child_id, child)| (*child_id, child.clone()))
            .collect();
        let mut failures = Vec::new();
        for (child_id, child) in children {
            let result = self
                .set_bypass_of(
                    child_id,
                    &child,
                    enabled,
                    runtime::bypass::BypassOrigin::Parent(id),
                )
                .await;
            match result {
                Ok(_) => {}
                // The child ended while the change spread: nothing to follow.
                Err(_)
                    if self
                        .handle(child_id)
                        .is_none_or(|now| now.lifecycle != Lifecycle::Active) => {}
                Err(error) => {
                    // A child that cannot follow would run under a policy the
                    // captain did not choose: cancel its runtime immediately.
                    child.session_cancel.cancel();
                    failures.push((child_id, error));
                }
            }
        }
        // Lifecycle teardown can wait for publications that need this gate.
        drop(_gate);
        if failures.is_empty() {
            Ok(reply)
        } else {
            let mut cleanup = Vec::new();
            for (child_id, error) in failures {
                let stopped = match self.close_session(child_id).await {
                    Ok(()) => "stopped".to_string(),
                    Err(stop) => format!("could not be stopped: {stop}"),
                };
                cleanup.push(format!("{child_id}: {error} ({stopped})"));
            }
            Err(ServerError::History(format!(
                "bypass changed for the session but not for its children: {}",
                cleanup.join("; ")
            )))
        }
    }

    /// One session's own change, durably recorded before it takes effect.
    async fn set_bypass_of(
        &self,
        id: SessionId,
        handle: &SessionHandle,
        enabled: bool,
        origin: runtime::bypass::BypassOrigin,
    ) -> Result<runtime::bypass::BypassReply, ServerError> {
        handle
            .status
            .set_bypass(enabled, origin, self.bypass_commit(id))
            .await
            .map_err(ServerError::History)
    }

    /// Simulates a killed process: runtime tasks are aborted at once and the
    /// registry is emptied without a teardown fence, so pending requests stay
    /// unresolved in the store for the next incarnation to expire.
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub async fn simulate_process_death(&self) {
        let handles: Vec<SessionHandle> = self
            .lock_sessions()
            .drain()
            .map(|(_, handle)| handle)
            .collect();
        for handle in handles {
            if let Some(task) = handle
                .runtime_task
                .lock()
                .ok()
                .and_then(|mut guard| guard.take())
            {
                task.abort();
                let _ = task.await;
            }
            handle.session_cancel.cancel();
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_shutdown_snapshot(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_shutdown_snapshot(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_watchdog_claim_write(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_watchdog_claim_write(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_budget_notice(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_budget_notice(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_watchdog_ownership(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_watchdog_ownership(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_lifecycle_claim(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_lifecycle_claim(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_watchdog_stop_write(&self) {
        self.test_points.fail_watchdog_stop_write()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_budget_notice_enqueue(&self) {
        self.test_points.fail_budget_notice_enqueue()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn budget_notice_failure_armed(&self) -> bool {
        self.test_points.budget_notice_failure_armed()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_watchdog_teardown(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_watchdog_teardown(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_child_registration(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_child_registration(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_child_bypass_gate(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_child_bypass_gate(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_bypass_commit(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_bypass_commit(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_bypass_commit(&self) {
        self.test_points.fail_bypass_commit()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_bypass_commit_after(&self, skip: usize) {
        self.test_points.fail_bypass_commit_after(skip)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_root_publication(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_root_publication(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_root_publication(&self) {
        self.test_points.fail_root_publication()
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_child_cleanup(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_child_cleanup(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_child_start(&self, publication: bool) {
        self.test_points.fail_child_start(publication)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_child_preparation(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_child_preparation(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_child_publication(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_child_publication(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_child_commit(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_child_commit(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_resume_registration(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_resume_registration(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn pause_skill_loading(&self, barrier: ChildPreparationBarrier) {
        self.test_points.pause_skill_loading(barrier)
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn fail_delivery_commit(&self, ordinal: usize) {
        self.test_points.fail_delivery_commit(ordinal)
    }

    fn bypass_commit(&self, id: SessionId) -> crate::bus::sequencer::AckedCommit {
        let history = self.history.clone();
        let bypass_seam = self.test_points.bypass_commit_seam();
        Box::new(move |envelope| {
            Box::pin(async move {
                if bypass_seam.before_commit().await {
                    return Err("injected bypass commit failure".into());
                }
                history.append_event_acked(id, envelope).await
            })
        })
    }

    pub(super) fn lock_sessions(&self) -> MutexGuard<'_, HashMap<SessionId, SessionHandle>> {
        // Poison recovery via into_inner: a panicking writer must not wedge
        // the registry (same policy as the runtime observers).
        match self.sessions.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    /// The aliases a cognition session can use: chat models with tools,
    /// from the same models.json a new session would load.
    pub fn list_models(&self, workspace: &Path) -> Result<Vec<(String, ModelConfig)>, ServerError> {
        let (config, _) = load_models(
            self.config.models_path.as_deref(),
            workspace,
            &self.config.config_dir,
        )?;
        Ok(config
            .models
            .into_iter()
            .filter(|(_, m)| m.api == ApiKind::Chat && m.supports_tools)
            .collect())
    }

    // The legacy catalog response still asks for a host default. Editor hooks
    // no longer choose models (October 2026); agent assignments are authoritative.
    pub fn default_model(&self, _unused: Option<&str>) -> Option<&str> {
        None
    }

    /// Reads the session's local instructions once and logs what became of
    /// each source. The snapshot lives on the actor for the whole session.
    async fn load_rules(&self, workspace: &Path, id: SessionId, resumed: bool) -> Instructions {
        if !self.host().local_instructions {
            return Instructions::default();
        }
        let roots = self.config.rules_roots.clone();
        let dir = workspace.to_path_buf();
        let rules = tokio::task::spawn_blocking(move || Instructions::load(&roots, &dir))
            .await
            .unwrap_or_default();
        super::rules_log::log(id, resumed, &rules);
        rules
    }

    /// Finds the session's skills once and logs what became of each file.
    pub(crate) async fn load_skills(
        &self,
        workspace: &Path,
        id: SessionId,
        resumed: bool,
        settings: &crate::settings::Settings,
    ) -> Skills {
        let roots = self.config.rules_roots.clone();
        let dir = workspace.to_path_buf();
        let settings = settings.clone();
        let skills = tokio::task::spawn_blocking(move || Skills::load(&roots, &dir, &settings))
            .await
            .unwrap_or_default();
        super::rules_log::log_skills(id, resumed, &skills);
        skills
    }

    /// Finds the agents of a session once: the built-ins and every agent file.
    pub(super) async fn load_agents(
        &self,
        workspace: &Path,
        id: SessionId,
        resumed: bool,
    ) -> Arc<Agents> {
        if let Some(agents) = &self.host().agents {
            return Arc::clone(agents);
        }
        let roots = AgentRoots {
            home: self.config.rules_roots.home.clone(),
            config_dir: Some(self.config.config_dir.clone()),
        };
        let dir = workspace.to_path_buf();
        let agents = tokio::task::spawn_blocking(move || Agents::load(&roots, &dir))
            .await
            .unwrap_or_default();
        super::rules_log::log_agents(id, resumed, &agents);
        Arc::new(agents)
    }

    /// The agent a session starts with. A new session takes the requested
    /// one (`build` by default), which must be primary-capable. A resumed one
    /// takes its stored agent (`build` for a row without one); one that no
    /// longer exists or can no longer be selected is an error, never a
    /// silent `build`.
    fn pick_agent(
        agents: &Agents,
        session_id: SessionId,
        requested: Option<&str>,
        resumed: Option<&ResumedSession>,
    ) -> Result<Arc<AgentDefinition>, ServerError> {
        if let Some(loaded) = resumed {
            let saved = loaded
                .meta
                .primary_agent
                .as_deref()
                .unwrap_or(crate::agent::definitions::BUILD);
            let unavailable = |reason: &str| ServerError::SavedAgentUnavailable {
                session: session_id.to_string(),
                agent: saved.to_string(),
                reason: reason.to_string(),
            };
            let definition = agents
                .get(saved)
                .ok_or_else(|| unavailable("no agent definition with this id was found"))?;
            if !definition.mode.is_primary() {
                return Err(unavailable("it is no longer a primary agent"));
            }
            return Ok(definition.clone());
        }
        let wanted = requested.unwrap_or(crate::agent::definitions::BUILD);
        match agents.get(wanted) {
            Some(definition) if definition.mode.is_primary() => Ok(definition.clone()),
            _ => Err(ServerError::UnknownAgent {
                agent: wanted.to_string(),
                available: primary_list(agents),
            }),
        }
    }

    /// The shared mint: resolves the model, builds the actor, spawns the
    /// sequencer (continuing at `last_seq + 1` when resuming),
    /// publishes `session.start` (fresh only), spawns the runtime with the
    /// history hooks, registers the handle. `resume_workspace` is the
    /// workspace a resume request named; the FRESH path passes its own.
    // Private, with exactly two callers (fresh and resume) that pass every
    // selection through unchanged; a parameter struct would only rename them.
    #[allow(clippy::too_many_arguments)]
    async fn spawn_session(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
        agent: Option<&str>,
        resumed: Option<ResumedSession>,
        resume_workspace: &Path,
        variant: &VariantChoice,
    ) -> Result<SessionId, ServerError> {
        self.spawn_session_kind(
            workspace,
            model,
            editor,
            agent,
            resumed,
            resume_workspace,
            variant,
            None,
            None,
            None,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn spawn_session_kind(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
        agent: Option<&str>,
        resumed: Option<ResumedSession>,
        resume_workspace: &Path,
        variant: &VariantChoice,
        child_policy: Option<ChildPolicy>,
        child_parent: Option<SessionId>,
        inherited: Option<SelectedModel>,
    ) -> Result<SessionId, ServerError> {
        // Held until the session is registered, so the shutdown drain, which waits for every
        // ticket, finds it in the registry and ends it normally.
        let _ticket = if child_parent.is_none() {
            Some(self.admit_work()?)
        } else {
            None
        };
        let folders = self.folders.read().await;
        let current = |path: &Path| {
            folders
                .get(path)
                .map_or(path, PathBuf::as_path)
                .to_path_buf()
        };
        let (workspace, resume_workspace) = (&current(workspace), &current(resume_workspace));
        let prepared = self
            .prepare_session_kind(
                workspace,
                model,
                editor,
                agent,
                resumed,
                resume_workspace,
                variant,
                child_policy,
                child_parent,
                inherited,
            )
            .await?;
        // Fresh root rows are visible before publication registers their runtime.
        // Install ownership before persistence, without taking the lifecycle gate:
        // callers such as /new may already hold it. The RAII token also releases
        // ownership if persistence/publication fails or this future is cancelled.
        let root_operation = if prepared.child_parent.is_none() && prepared.resumed.is_none() {
            let _admission = self.admission_gate.lock().await;
            Some(self.own_child_operation(prepared.session_id))
        } else {
            None
        };
        self.store_prepared(&prepared).await?;
        if root_operation.is_some() {
            self.test_points.park(ParkPoint::RootPublication).await;
            if self.test_points.take_root_publication_failure() {
                return Err(ServerError::History(
                    "injected root publication failure".into(),
                ));
            }
        }
        let result = self.publish_session(prepared).await;
        if root_operation.is_some() {
            let _admission = self.admission_gate.lock().await;
            drop(root_operation);
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn prepare_session_kind(
        &self,
        workspace: &Path,
        model: Option<&str>,
        editor: bool,
        agent: Option<&str>,
        resumed: Option<ResumedSession>,
        resume_workspace: &Path,
        variant: &VariantChoice,
        child_policy: Option<ChildPolicy>,
        child_parent: Option<SessionId>,
        inherited: Option<SelectedModel>,
    ) -> Result<PreparedSession, ServerError> {
        let mut built_with = self.compositions.load(std::sync::atomic::Ordering::Acquire);
        // A stored conversation may run a model the host no longer lets read it: it takes the
        // composition up again at its next message, which moves it.
        if resumed.is_some() && self.host().only_model.is_some() {
            built_with = built_with.wrapping_sub(1);
        }
        // Resume keeps the stored model/editor/workspace (the stored row is
        // the authority); a fresh session honors the request's.
        let session_id = match &resumed {
            Some(loaded) => loaded.meta.id,
            // NB: NOT Ulid::default() — that is the nil ULID; every fresh
            // session must mint its own id.
            None => Ulid::generate(),
        };
        let (workspace, mut alias, editor) = match &resumed {
            Some(loaded) => (
                PathBuf::from(&loaded.meta.workspace),
                loaded.meta.model.clone(),
                loaded.meta.editor,
            ),
            None => {
                let alias = model.unwrap_or("");
                (workspace.to_path_buf(), alias.to_string(), editor)
            }
        };
        // A host that checks every action never runs a root session under yolo: refused before
        // the agents, the model catalogue or the model are read, so a session that never runs
        // fetches and writes nothing. Checked again on the settings the preparation captures.
        if child_policy.is_none()
            && self.host().gate.is_some()
            && matches!(self.capture_settings()?.yolo(), Ok(true))
        {
            return Err(ServerError::PermissionSkipRefused { mode: "yolo" });
        }
        // The agent is chosen before anything is built or written: an unknown
        // agent fails a fresh session, an unavailable saved one fails the
        // resume, and neither leaves a row behind.
        let agents = self
            .load_agents(&workspace, session_id, resumed.is_some())
            .await;
        let captured = self.capture_preparation(&workspace)?;
        let settings = &captured.settings;
        // The same refusal on the settings this preparation goes on with, in case `config.json`
        // turned yolo on since the check above.
        if child_policy.is_none()
            && self.host().gate.is_some()
            && matches!(settings.yolo(), Ok(true))
        {
            return Err(ServerError::PermissionSkipRefused { mode: "yolo" });
        }
        let wanted = if agent.is_none() && resumed.is_none() && child_parent.is_none() {
            Some(settings.default_agent().map_err(ServerError::History)?)
        } else {
            agent
        };
        let role = if child_parent.is_some() {
            let wanted = agent.unwrap_or_default();
            agents
                .get(wanted)
                .filter(|definition| definition.mode.is_subagent())
                .cloned()
                .ok_or_else(|| ServerError::UnknownAgent {
                    agent: wanted.to_string(),
                    available: agents
                        .all()
                        .filter(|definition| definition.mode.is_subagent())
                        .map(|definition| definition.id.to_string())
                        .collect::<Vec<_>>()
                        .join(", "),
                })?
        } else {
            Self::pick_agent(&agents, session_id, wanted, resumed.as_ref())?
        };
        let mut inherited = inherited;
        let mut assignment_variant = variant.clone();
        let mut captured_model = None;
        let mut assignment_warning = None;
        let mut provenance = resumed.as_ref().and_then(|r| r.meta.provenance.clone());
        let initial_override = {
            if let Some(loaded) = &resumed
                && let Some(saved) = loaded.meta.agent_overrides.get(role.id.as_str())
                && saved
                    .model
                    .as_ref()
                    .is_some_and(|model| model != &loaded.meta.model)
            {
                return Err(ServerError::History(
                    "saved agent override disagrees with effective model".into(),
                ));
            }
            let assignment = self.assigned_from_snapshot(
                &captured,
                &agents,
                role.id.as_str(),
                child_parent.is_some(),
            )?;
            if resumed.is_none() {
                if child_parent.is_some() {
                    if let Some((name, choice, resolved, warning, source)) = assignment {
                        provenance = Some(source);
                        captured_model = Some(resolved);
                        assignment_warning = warning;
                        alias = name;
                        assignment_variant = choice;
                        inherited = None;
                    }
                } else if let Some(explicit) = model {
                    provenance = Some(super::store::SelectionProvenance {
                        model: super::store::ModelSource::Override,
                        variant: super::store::VariantSource::ModelDefault,
                    });
                    alias = explicit.into();
                } else if let Some((name, choice, resolved, warning, source)) = assignment {
                    provenance = Some(source);
                    captured_model = Some(resolved);
                    assignment_warning = warning;
                    alias = name;
                    if *variant == VariantChoice::Default {
                        assignment_variant = choice;
                    }
                }
            }
            (resumed.is_none()
                && child_parent.is_none()
                && (model.is_some() || *variant != VariantChoice::Default))
                .then(|| super::store::AgentOverride {
                    model: model.map(str::to_owned),
                    variant: variant.clone().into(),
                })
        };
        if resumed.is_none() {
            if inherited.is_some() {
                provenance = Some(super::store::SelectionProvenance {
                    model: super::store::ModelSource::Parent,
                    variant: super::store::VariantSource::Parent,
                });
            }
            if child_parent.is_none()
                && *variant != VariantChoice::Default
                && let Some(source) = &mut provenance
            {
                source.variant = super::store::VariantSource::Override;
            }
        }
        if captured_model.is_none() && inherited.is_none() {
            captured_model = Some({
                let name = crate::provider::model_name::ModelName::parse(&alias, &captured.catalog)
                    .map_err(|e| ServerError::History(e.to_string()))?;
                captured.catalog.resolve_name(&name)?
            });
        }
        #[cfg(test)]
        {
            let barrier = self.preparation_barrier.lock().unwrap().take();
            if let Some(barrier) = barrier {
                barrier.reached.notify_one();
                barrier.release.notified().await;
            }
        }
        let (resolved, api_key, snapshot, save_late, models_file) =
            if let Some(selection) = &inherited {
                let execution = selection
                    .execution
                    .as_ref()
                    .expect("live parent has execution configuration");
                let resolved = execution.resolved.clone();
                let models_file = self
                    .config
                    .models_path
                    .clone()
                    .unwrap_or_else(|| resume_workspace.join("models.json"));
                let snapshot = selection
                    .resolution
                    .as_ref()
                    .expect("live parent has a resolution")
                    .as_ref()
                    .clone();
                let api_key = execution.api_key.clone();
                (resolved, api_key, snapshot, false, models_file)
            } else {
                self.resolve_for_spawn(
                    session_id,
                    &workspace,
                    &alias,
                    resumed.as_ref(),
                    captured_model.map(|model| (model, captured.path.clone())),
                )
                .await?
            };
        // A resume keeps the variant the row saved; a fresh session takes the
        // request's choice. Either way it is checked against what the alias
        // offers now, before anything is written.
        let (selected, offered) = if let Some(selection) = &inherited {
            (selection.variant.clone(), (*selection.offer).clone())
        } else {
            self.select_variant(
                session_id,
                &alias,
                &resolved,
                &api_key,
                &models_file,
                match &resumed {
                    Some(loaded) => {
                        VariantStart::Saved(loaded.meta.variant.as_deref().map(|name| {
                            resolve::SavedVariant {
                                name,
                                override_json: loaded.meta.variant_override.as_deref(),
                            }
                        }))
                    }
                    None => VariantStart::Choice(&assignment_variant),
                },
            )
            .await?
        };
        // A resume with a readable offer keeps the saved override current
        // with the definition it now has.
        if let (Some(loaded), Some(chosen)) = (&resumed, &selected) {
            let current = serde_json::to_string(&chosen.1).ok();
            if offered.known && current != loaded.meta.variant_override {
                self.history
                    .set_variant(session_id, Some(chosen))
                    .await
                    .map_err(ServerError::History)?;
            }
        }
        let limits = ContextLimits::from_resolution(
            &alias,
            selected.as_ref().map(|(name, _)| name.as_str()),
            &snapshot,
            resolved.model.max_output_tokens,
        )
        .map_err(|e| ServerError::ImpossibleBudget {
            alias: alias.clone(),
            reason: e.to_string(),
        })?;
        let session_cancel = CancellationToken::new();
        let execution = Arc::new(EffectiveExecution {
            scratch_choice: match &child_policy {
                Some((_, _, _, choice, _, _)) => choice.clone(),
                None => match settings.permissions_scratch_dirs() {
                    Ok(paths) => paths,
                    Err(error) => {
                        warn_scratch_once(&error);
                        Vec::new()
                    }
                },
            },
            yolo: match &child_policy {
                Some((_, _, _, _, yolo, _)) => *yolo,
                None => match settings.yolo() {
                    Ok(yolo) => yolo,
                    Err(error) => {
                        tracing::warn!("yolo ignored: {error}");
                        false
                    }
                },
            },
            resolved: resolved.clone(),
            api_key: api_key.clone(),
        });
        // A child keeps the MCP tools its parent held when it was created. A root session
        // starts with what is ready now and refreshes it between two turns.
        let mcp_tools = match &child_policy {
            Some((_, _, _, _, _, inherited)) => {
                crate::mcp::InstalledTools::frozen(inherited.clone())
            }
            None => crate::mcp::InstalledTools::from_inventory(self.mcp.inventory()),
        };
        let mcp_registry = mcp_tools.get();
        let mut actor = match &child_policy {
            Some((allowed, read_only, _, _, _, _)) => build_child_actor(
                &workspace,
                &self.config.config_dir,
                resolved,
                api_key,
                session_cancel.child_token(),
                allowed.clone(),
                *read_only,
                &mcp_registry,
                self.client_cache.clone(),
            ),
            None => build_actor(
                &workspace,
                &self.config.config_dir,
                resolved,
                api_key,
                session_cancel.child_token(),
                &mcp_registry,
                self.client_cache.clone(),
            ),
        };
        // A subagent hands its tools the secrets of the tree it works for.
        let secret_owner = match child_parent {
            Some(parent) => self.secret_owner(parent)?,
            None => session_id,
        };
        actor.tool_context.secrets = Some(self.secret_access(secret_owner, &workspace));
        if child_policy.is_none() {
            self.register_root_tools(&mut actor, session_id, &role);
        }
        if let Some(loaded) = &resumed {
            actor.transcript = loaded.transcript.clone();
            actor.compaction = loaded.compaction.clone();
            // Reasoning of the models the conversation moved away from stays
            // out of the projection, as before the stop.
            actor.reasoning_floor = loaded
                .meta
                .reasoning_floor
                .map_or(0, |floor| usize::try_from(floor).unwrap_or(usize::MAX))
                .min(actor.transcript.len());
            // The task the watchdog judges progress against: the Captain's
            // latest stored words, not a navigator wake.
            actor.captain_task = self
                .history
                .latest_captain_message(session_id)
                .await
                .map_err(ServerError::History)?;
            // The Captain's goal survives a stop and a restart: it is the fold of the stored
            // goal events, the same fold the ledger reads.
            let goal_events = self
                .history
                .goal_events(session_id)
                .await
                .map_err(ServerError::History)?;
            *actor.goal.lock().unwrap_or_else(|e| e.into_inner()) =
                withnav_client_api::goal::GoalLog::fold(&goal_events);
        }
        actor.rules = self
            .load_rules(&workspace, session_id, resumed.is_some())
            .await;
        let mut skills = self
            .load_skills(
                &workspace,
                session_id,
                resumed.is_some(),
                &captured.settings,
            )
            .await;
        skills.validation = Arc::new(crate::agent::skills::validation::SkillValidation {
            data_dir: Some(self.config.data_dir.clone()),
            ..Default::default()
        });
        actor.set_skills(skills);
        actor.permission_dirs = crate::agent::actor::PermissionDirs {
            config: Some(self.config.config_dir.clone()),
            data: Some(self.config.data_dir.clone()),
            temp: crate::permission::floor::system_temp_roots(),
        };
        actor.permission_session = session_id.to_string();
        actor.attachment_loader = self.attachments.clone().map(|store| {
            Arc::new(super::attachments::SessionLoader {
                store,
                session_id: session_id.to_string(),
            }) as crate::agent::images::SharedLoader
        });
        if self.preparation_snapshot.is_none() && self.host().only_model.is_none() {
            actor.compaction_decision = compaction_decision(
                self.config.models_path.as_deref(),
                &workspace,
                &self.config,
                session_id,
                self.client_cache.clone(),
            );
        }
        actor.compaction_catalog = Some(self.catalog.clone());
        actor.yolo = execution.yolo;
        actor.review = review_mode(settings);
        // An unavailable database is an explicit degraded mode: no rules can
        // be read or saved, but the floor and permission flows still apply.
        // Opened on the blocking pool: the database may wait on another
        // connection's write for its busy timeout.
        let opened = {
            let data_dir = self.config.data_dir.clone();
            // A kept question's decision row stays pending for its answer.
            let expire =
                (resumed.is_some() && !self.host().keeps_questions).then(|| session_id.to_string());
            tokio::task::spawn_blocking(move || {
                let store = crate::permission::store::PermissionStore::open(&data_dir)?;
                if let Some(session) = expire
                    && let Err(error) = store.expire_pending(&session)
                {
                    tracing::warn!(%error, "pending permission decisions not expired");
                }
                Ok(store)
            })
            .await
            .unwrap_or_else(|error| {
                Err(crate::permission::store::Error::Invalid(error.to_string()))
            })
        };
        match opened {
            Ok(store) => {
                actor.permission_store = Some(Arc::new(store));
            }
            Err(error) => {
                let reason = format!(
                    "{}: {error}",
                    self.config.data_dir.join("withnav.db").display()
                );
                tracing::warn!(%reason, "permission rules unavailable; decisions will not be recorded");
                actor.permission_store = None;
                actor.permissions_unavailable = Some(reason);
            }
        }
        self.add_scratch(&mut actor, &execution);
        if let Some((_, _, captain_task, _, _, _)) = &child_policy {
            actor.captain_task = captain_task.clone();
        }
        self.apply_compaction_settings(&mut actor, &workspace)
            .await?;
        let incarnation = Ulid::generate();
        let actor_cx = super::hooks::StartedSession {
            id: session_id,
            workspace: workspace.clone(),
            editor,
            resumed: resumed.is_some(),
            incarnation,
        };
        self.hooks.configure_session_actor(&actor_cx, &mut actor);
        // The host's ceiling applies to whatever the build, the service and the hooks
        // installed; the actor keeps checking it for tools that arrive later.
        let host = self.host();
        actor.registry.retain(|name| host.permits(name));
        actor.host = host;
        if child_policy.is_some() {
            actor.max_steps = crate::agent::run_loop::max_steps();
        }
        if let Some((allowed, _, _, _, _, _)) = &child_policy {
            actor
                .registry
                .retain(|name| allowed.get(name).copied().unwrap_or(false));
        }
        // A permission request does not outlive the process that asked it, unless the host
        // keeps its questions: its calls are settled as interrupted and never run again.
        let mut asked_turn = None;
        let expired = match &resumed {
            Some(_) => {
                let mut open = self.unresolved_permissions(session_id).await?;
                let kept = open.last().filter(|_| actor.host.keeps_questions).and_then(
                    |(_, _, payload)| {
                        asked_turn = payload["turn_id"].as_str()?.parse().ok();
                        serde_json::from_value::<KeptRequest>(payload["resume"].clone()).ok()
                    },
                );
                let refused = actor.restore_question(kept).await;
                actor.settle_unanswered_calls();
                // A question the host refused at this resume is settled for good: stored now,
                // so a later resume never finds it waiting again.
                if refused {
                    self.history
                        .save_transcript(session_id, actor.transcript.clone())
                        .await
                        .map_err(ServerError::History)?;
                }
                let held = actor.pending_permission().map(|request| request.id);
                open.retain(|(request_id, ..)| Some(*request_id) != held);
                open
            }
            None => Vec::new(),
        };

        Ok(PreparedSession {
            provenance,
            assignment_warning,
            initial_override,
            execution,
            session_id,
            workspace,
            alias,
            editor,
            resumed,
            actor,
            agents,
            role,
            snapshot,
            selected,
            offered,
            limits,
            session_cancel,
            expired,
            asked_turn,
            save_late,
            child_parent,
            mcp_tools,
            incarnation,
            built_with,
        })
    }

    /// Gives `actor` what `config.json` says now of how a conversation is compacted.
    pub(super) async fn apply_compaction_settings(
        &self,
        actor: &mut AgentActor,
        workspace: &Path,
    ) -> Result<(), ServerError> {
        actor.compaction_writer = None;
        if self.preparation_snapshot.is_none()
            && self.host().only_model.is_none()
            && let Ok((models, _)) = crate::provider::config::load_models(
                self.config.models_path.as_deref(),
                workspace,
                &self.config.config_dir,
            )
        {
            let settings = crate::settings::load(&self.config.config_dir)
                .map_err(|e| ServerError::History(e.to_string()))?;
            actor.compaction_chunk_tokens = settings
                .compaction_chunk_tokens()
                .map_err(ServerError::History)?;
            if settings.compaction_writer().map_err(ServerError::History)? == "metacognition" {
                actor.compaction_writer = async {
                    let assigned = crate::provider::layers::assigned(
                        &models,
                        &self.config.config_dir,
                        crate::provider::assignments::Layer::Metacognition,
                    )
                    .ok()?;
                    let resolved = &assigned.resolved;
                    let api_key = crate::provider::auth::resolve_key(
                        &self.config.config_dir,
                        &resolved.provider_name,
                        resolved.provider.api_key_env.as_deref(),
                    )
                    .ok()?;
                    let chat = crate::provider::catalog::resolve_chat(
                        &self.catalog,
                        resolved,
                        &api_key,
                        &self.client_cache,
                    )
                    .await
                    .ok()?;
                    let variant = crate::provider::layers::chat_variant(&assigned, &chat).ok()?;
                    let max_tokens = resolved
                        .model
                        .max_output_tokens
                        .map(|n| n.min(crate::agent::compaction::SUMMARY_MAX_BYTES as u64));
                    let budget = crate::agent::context::Budget::compute(
                        chat.window,
                        chat.max_input_tokens,
                        max_tokens,
                        chat.reported_output,
                    )
                    .ok()?;
                    Some(crate::agent::compaction::SummaryWriter {
                        provider: resolved.provider.clone(),
                        api_key,
                        model: resolved.model.model.clone(),
                        variant,
                        max_tokens,
                        input_budget: budget.input_budget,
                        max_message_tokens: resolved.model.max_message_tokens,
                    })
                }
                .await;
            }
        }
        Ok(())
    }

    /// The tools only a root session holds: the memory register's and a primary agent's
    /// delegation.
    pub(super) fn register_root_tools(
        &self,
        actor: &mut AgentActor,
        session_id: SessionId,
        role: &AgentDefinition,
    ) {
        if !role.mode.is_primary() {
            return;
        }
        if role.access != crate::agent::definitions::AgentAccess::ReadOnly {
            use crate::tools::memory_scope::{Action, MemoryScope};
            for action in Action::ALL {
                actor.registry.register(Box::new(MemoryScope {
                    service: self.clone(),
                    session: session_id,
                    action,
                }));
            }
        }
        actor.registry.register(Box::new(
            crate::tools::decide_subagent::DecideSubagent::new(self.clone(), session_id),
        ));
        actor
            .registry
            .register(Box::new(crate::tools::steer_subagent::SteerSubagent::new(
                self.clone(),
                session_id,
            )));
        actor
            .registry
            .register(Box::new(crate::tools::task::TaskTool::new(
                self.clone(),
                session_id,
            )));
    }

    /// Makes the session's scratch folders and gives the actor the right to write there.
    pub(super) fn add_scratch(&self, actor: &mut AgentActor, execution: &EffectiveExecution) {
        let config_root = scratch_config_root(&self.config.config_dir);
        for path in &execution.scratch_choice {
            let path = match scratch_candidate(config_root.as_deref(), path) {
                Ok(path) => path,
                Err(error) => {
                    warn_scratch_once(&error);
                    continue;
                }
            };
            match prepare_scratch(&path) {
                Ok(root) => {
                    actor.tool_context.writable_roots.push(root.clone());
                    actor.scratch_roots.push(root);
                }
                Err(error) => warn_scratch_once(&error),
            }
        }
    }

    async fn store_prepared(&self, prepared: &PreparedSession) -> Result<(), ServerError> {
        let mut overrides = super::store::AgentOverrides::new();
        if let Some(value) = &prepared.initial_override {
            overrides.insert(prepared.role.id.to_string(), value.clone());
        }
        self.history
            .record_session_with_provenance(
                prepared.session_id,
                &prepared.workspace.display().to_string(),
                &prepared.alias,
                prepared.editor,
                Some(&prepared.snapshot),
                prepared.selected.as_ref(),
                (prepared.resumed.is_none() && !prepared.role.id.is_build())
                    .then(|| prepared.role.id.as_str()),
                &overrides,
                prepared.provenance.as_ref(),
            )
            .await
            .map_err(ServerError::History)?;
        if prepared.save_late {
            self.save_snapshot(prepared.session_id, &prepared.snapshot)
                .await
                .map_err(ServerError::History)?;
        }
        Ok(())
    }

    async fn publish_session(&self, prepared: PreparedSession) -> Result<SessionId, ServerError> {
        let PreparedSession {
            provenance,
            assignment_warning,
            initial_override: _,
            execution,
            session_id,
            workspace,
            alias,
            editor,
            resumed,
            mut actor,
            agents,
            role,
            snapshot,
            selected,
            offered,
            limits,
            session_cancel,
            expired,
            asked_turn,
            save_late: _,
            child_parent,
            mcp_tools,
            incarnation,
            built_with,
        } = prepared;
        let next_seq = resumed
            .as_ref()
            .map(|loaded| loaded.meta.last_seq + 1)
            .unwrap_or(0);
        if resumed.is_some() {
            self.test_points.park(ParkPoint::ResumeRegistration).await;
        }
        // The in-memory ring of a fresh session starts empty with no floor.
        // A resumed one starts with the stored `last_seq` as its floor: the
        // ring never holds the conversation's past (only the store does), so
        // it must refuse a replay it cannot serve gaplessly — the fallback
        // path then answers `Resync` instead of a partial history.
        let bus = match resumed.as_ref() {
            Some(loaded) => SessionBus::starting_after(loaded.meta.last_seq),
            None => SessionBus::new(),
        };
        let is_resume = resumed.is_some();

        // History hooks: a persisting emitter + a turn-end transcript
        // snapshot.
        let history = self.history.clone();
        if child_parent.is_some() {
            self.unpublished_children
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(session_id);
        }
        let mut emitter = super::store::PersistingEmitter::new(session_id, bus, (*history).clone());
        if let Some((parent_id, parent)) =
            child_parent.and_then(|id| self.handle(id).map(|h| (id, h)))
        {
            emitter = emitter.with_permission_mirror(session_id, parent_id, parent.sequencer);
        }
        let root_watchdog = if child_parent.is_none() && self.preparation_snapshot.is_none() {
            Some(self.prepare_root_watchdog(&workspace, session_id)?)
        } else {
            None
        };
        let sequencer = Sequencer::spawn(session_id, emitter, next_seq);
        let progress_sequencer = sequencer.clone();
        actor.compaction_progress = Some(Arc::new(move |pass, total| {
            let _ = progress_sequencer.publish(Candidate::new(
                EventKind::ContextCompacting,
                serde_json::json!({"pass":pass,"total":total}),
            ));
        }));
        // A resumed session starts with bypass off, said in its history
        // before its runtime can run anything.
        let resumed_bypass_seq = if is_resume {
            Some(
                sequencer
                    .commit_acked(
                        Candidate::new(
                            EventKind::SessionBypass,
                            serde_json::json!({
                                "enabled": false,
                                "by": runtime::bypass::BypassOrigin::Resume.by()
                            }),
                        ),
                        self.bypass_commit(session_id),
                    )
                    .await
                    .map_err(ServerError::History)?,
            )
        } else {
            None
        };

        let mut awaiting_fresh_captain = false;
        if is_resume && child_parent.is_none() {
            let events = self
                .history
                .watchdog_events(session_id)
                .await
                .map_err(ServerError::History)?;
            let mut pending = None;
            for event in events {
                if event.kind == "agent.yield" && event.payload["kind"] == "watchdog" {
                    pending = serde_json::from_value::<runtime::PauseToken>(
                        event.payload["details"]["pause_token"].clone(),
                    )
                    .ok();
                }
                if event.kind == "command.result"
                    && event.payload["name"] == "watchdog"
                    && event.payload["data"]["resolution"].is_string()
                {
                    pending = None;
                    awaiting_fresh_captain = matches!(
                        event.payload["data"]["resolution"].as_str(),
                        Some("expired" | "superseded")
                    );
                }
                if event.kind == "command.result"
                    && event.payload["name"] == "watchdog"
                    && (event.payload["data"]["captain_committed"] == true
                        || event.payload["data"]["driver_committed"] == true)
                {
                    awaiting_fresh_captain = false;
                }
            }
            if let Some(token) = pending {
                awaiting_fresh_captain = true;
                runtime::publish_pause_resolution(&sequencer, token, "expired");
            }
        }
        if root_watchdog
            .as_ref()
            .is_some_and(|watchdog| watchdog.unavailable())
            && actor.max_steps == usize::MAX
        {
            actor.max_steps = crate::agent::run_loop::WATCHDOG_FALLBACK_STEPS;
        }

        for (request_id, tool_call_id, _) in expired {
            let payload = serde_json::to_value(crate::bus::event::PermissionResolved {
                child_session_id: None,
                request_id,
                tool_call_id,
                resolution: crate::bus::event::PermissionResolution::Expired,
            })
            .unwrap_or(serde_json::Value::Null);
            let _ = sequencer.publish(Candidate::new(EventKind::PermissionResolved, payload));
        }

        if !is_resume {
            // session.start is seq 0, sequenced before the runtime exists.
            let _ = sequencer.publish(start_candidate(&workspace));
        }
        if let Some(warning) = assignment_warning {
            sequencer.publish(Candidate::new(EventKind::CommandResult, serde_json::json!({"operation_id":Ulid::generate(),"name":"model_assignment","ok":true,"data":{"warning":warning}}))).map_err(|_| ServerError::SessionStopping)?;
        }
        // THEN the runtime task; the handle is retained so /stop can await
        // the interrupted turn's events before the session.end fence.
        let (inbox_tx, inbox) = ActorInbox::channel();
        let permissions = inbox.permission_sender();
        let saver_history = history.clone();
        let on_turn_end: Option<crate::bus::runtime::TurnEndHook> =
            Some(Box::new(move |transcript: &[ChatMessage]| {
                let history = history.clone();
                let transcript = transcript.to_vec();
                Box::pin(async move {
                    let _ = history.save_transcript(session_id, transcript).await;
                })
            }));
        let completion: Option<crate::bus::runtime::CompletionHook> =
            if let Some(parent) = child_parent {
                let service = self.clone();
                Some(Box::new(move |message, outcome| {
                    use crate::bus::runtime::CompletionOutcome;
                    if let CompletionOutcome::Budget { evidence, park } = outcome {
                        let service = service.clone();
                        tokio::spawn(async move {
                            service
                                .deliver_budget_notice(parent, session_id, park, evidence)
                                .await;
                        });
                        return;
                    }
                    let status = match outcome {
                        CompletionOutcome::Done => "done",
                        CompletionOutcome::Failed => "failed",
                        CompletionOutcome::Stopped => "stopped",
                        CompletionOutcome::Parked | CompletionOutcome::Budget { .. } => return,
                    };
                    let service = service.clone();
                    tokio::spawn(async move {
                        let Some(handle) = service.handle(session_id) else {
                            return;
                        };
                        let Some((message, outcome)) =
                            handle.status.watchdog.natural_outcome((message, outcome))
                        else {
                            return;
                        };
                        handle.status.watchdog.supervisor_cancel.cancel();
                        let result = message.text.clone();
                        let (text, _) = crate::tools::bound_output(&result, 16 * 1024);
                        let _ = service
                            .finish_child(
                                parent,
                                session_id,
                                status,
                                (outcome != CompletionOutcome::Done).then(|| result.clone()),
                                text,
                            )
                            .await;
                    });
                }))
            } else {
                None
            };
        let mut runtime_status =
            runtime::RuntimeStatus::with_selection(AgentSelection::new(agents, role));
        runtime_status.permissions_unavailable = actor.permissions_unavailable.clone();
        if let Some(parent) = child_parent.and_then(|parent| self.handle(parent)) {
            let captain = parent
                .status
                .captain_messages
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone();
            *runtime_status
                .parent_captain
                .lock()
                .unwrap_or_else(|e| e.into_inner()) = Some(captain);
        }
        let status = Arc::new(runtime_status);
        status.init_variant(selected.clone());
        if let Some(turn_id) = asked_turn
            && let Some(request) = actor.pending_permission()
        {
            status.restore_permission(request, turn_id);
        }
        if let Some(seq) = resumed_bypass_seq {
            *status.bypass.lock().unwrap_or_else(|e| e.into_inner()) =
                crate::agent::actor::BypassState {
                    enabled: false,
                    seq,
                };
        }
        if child_parent.is_none() {
            let history = self.history.clone();
            let captain_sequencer = sequencer.clone();
            status.install_captain_commit(Arc::new(move |transcript| {
                let (history, sequencer) = (history.clone(), captain_sequencer.clone());
                Box::pin(async move {
                    let candidate = Candidate::new(EventKind::CommandResult, serde_json::json!({
                        "name":"watchdog","ok":true,"operation_id":Ulid::generate(),
                        "data":{"captain_committed":true,"message":"Fresh captain instruction checkpointed"}
                    }));
                    sequencer.commit_acked(candidate, Box::new(move |envelope| Box::pin(async move {
                        history.consume_completions_shared(session_id,vec![],transcript,Some(envelope)).await
                    }))).await.map(|_| ()).map_err(|error| error.to_string())
                })
            }));
        }
        status
            .awaiting_fresh_captain
            .store(awaiting_fresh_captain, std::sync::atomic::Ordering::Release);
        *status
            .watchdog_fallback_notice
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = root_watchdog
            .as_ref()
            .filter(|_| actor.max_steps == crate::agent::run_loop::WATCHDOG_FALLBACK_STEPS)
            .and_then(|watchdog| watchdog.notice.clone());
        if child_parent.is_none() {
            let pending_history = self.history.clone();
            let eligible_history = self.history.clone();
            status.install_boundary_eligible(Arc::new(move || {
                let history = eligible_history.clone();
                Box::pin(async move {
                    Ok(history
                        .unconsumed_completions(session_id)
                        .await?
                        .iter()
                        .any(|(_, payload, _)| payload["delivery"] == "steer"))
                })
            }));
            status.install_pending_notice(Arc::new(move |id| {
                let history = pending_history.clone();
                Box::pin(async move {
                    Ok(history
                        .unconsumed_completions(session_id)
                        .await?
                        .iter()
                        .any(|(child, _, _)| *child == id))
                })
            }));
            let history = self.history.clone();
            let delivery_sequencer = sequencer.clone();
            let delivery_seam = self.test_points.delivery_seam();
            status.install_delivery(Arc::new(move |transcript, mid_turn| {
                let history = history.clone();
                let sequencer = delivery_sequencer.clone();
                let delivery_seam = delivery_seam.clone();
                Box::pin(async move {
                    let mut notices = history.unconsumed_completions(session_id).await?;
                    notices.retain(|(_, payload, _)| !mid_turn || payload["delivery"] == "steer");
                    if notices.is_empty() {
                        return Ok(None);
                    }
                    let mut transcript = transcript.to_vec();
                    let mut consumed = false;
                    for (child, payload, result) in notices {
                        let mut result = crate::tools::bound_output(&result, 15 * 1024).0;
                        let mut text = serde_json::json!({
                            "untrusted_subagent_output": true,
                            "child_session_id": payload.get("child_session_id").cloned().unwrap_or(serde_json::json!(child)),
                            "agent": payload["agent"],
                            "outcome": payload["outcome"],
                            "result": result,
                            "reason": payload.get("reason"),
                        })
                        .to_string();
                        while text.len() > 16 * 1024 {
                            result = crate::tools::bound_output(&result, result.len() / 2).0;
                            text = serde_json::json!({"untrusted_subagent_output":true,
                                "child_session_id":payload.get("child_session_id").cloned().unwrap_or(serde_json::json!(child)),
                                "agent":payload["agent"],"outcome":payload["outcome"],"result":result,
                                "reason":payload.get("reason")}).to_string();
                        }
                        let event = super::subagents::live_result::candidate(child, &payload, &text);
                        transcript.push(ChatMessage::User { provenance: crate::provider::openai::UserProvenance::Subagent, content: text, images: Vec::new() });
                        let committed_transcript = transcript.clone();
                        let committed_history = history.clone();
                        let delivery_seam = delivery_seam.clone();
                        let result = sequencer.commit_acked(event, Box::new(move |envelope| Box::pin(async move {
                            if delivery_seam.should_fail_commit() {
                                return Err("injected delivery commit failure".into());
                            }
                            committed_history.consume_completions_shared(session_id, vec![child], committed_transcript, Some(envelope)).await
                        }))).await;
                        if let Err(message) = result {
                            transcript.pop();
                            return Err(crate::agent::boundary::BoundaryError { message, committed: consumed.then_some(transcript) });
                        }
                        consumed = true;
                    }
                    if !consumed { return Ok(None); }
                    Ok(Some(transcript))
                })
            }));
        }
        // A compaction is saved with the transcript, in one acknowledged write.
        status.install_checkpoint_saver(Arc::new(move |transcript, compaction| {
            let history = saver_history.clone();
            Box::pin(async move {
                history
                    .save_checkpoint(session_id, transcript, &compaction)
                    .await
            })
        }));
        // The selection history is the stored `model.changed` events: a
        // resumed conversation goes on counting from the last one.
        let revision = if is_resume {
            self.history
                .model_events(session_id)
                .await
                .map_err(ServerError::History)?
                .last()
                .and_then(|event| event.payload["revision"].as_u64())
                .unwrap_or(1)
        } else {
            1
        };
        let selected_model = Arc::new(Mutex::new(SelectedModel {
            provenance,
            role: status.selection.current(),
            agent: status.selection.current().id.to_string(),
            execution: Some(execution),
            alias: alias.clone(),
            resolution: Some(Arc::new(snapshot.clone())),
            revision,
            variant: selected,
            offer: Arc::new(offered),
        }));
        // A new workspace entry loads its flows and reads their validations
        // from the permission database: built on the blocking pool.
        let runtime = if self.preparation_snapshot.is_some() {
            None
        } else {
            let (host, workspace) = (self.flows.clone(), workspace.clone());
            tokio::task::spawn_blocking(move || host.runtime(&workspace))
                .await
                .ok()
                .flatten()
        };
        let flows = child_parent.is_none().then(|| runtime.clone()).flatten();
        actor.tool_flows = match &flows {
            Some(runtime) => Some(super::flows::hook(
                runtime,
                session_id.to_string(),
                selected_model.clone(),
                status.clone(),
                sequencer.clone(),
            )),
            // A subagent's calls are judged by the same permission flows as
            // its parent's; flow effects stay with the root session.
            None => runtime.map(|runtime| {
                let effects: Arc<dyn crate::flows::runtime::FlowEffects> =
                    match child_parent.and_then(|parent| self.handle(parent)) {
                        Some(parent) => Arc::new(super::flows::ChildEffects {
                            parent: parent.sequencer,
                        }),
                        None => Arc::new(crate::flows::runtime::NoEffects),
                    };
                runtime.tool_hook_with_effects(
                    session_id.to_string(),
                    selected_model.clone(),
                    effects,
                )
            }),
        };
        // What he confirms later for this conversation alone is let through its own clients.
        if let Some(gate) = self.client_cache.gate().cloned() {
            let confirmed = status.confirmed_reader.clone();
            actor.client_cache = Arc::new(crate::provider::openai::ClientCache::gated(
                crate::provider::openai::Gate(Arc::new(move |reader, model| {
                    let his = confirmed
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .is_some_and(|c| c.reader == *reader && c.model == model);
                    match his {
                        true => Ok(true),
                        false => (gate.0)(reader, model),
                    }
                })),
            ));
        }
        status.install_model_switcher(self.model_switcher(
            session_id,
            workspace.clone(),
            selected_model.clone(),
            child_parent.is_some(),
        ));
        let limits = limits.with_sources(&actor.rules, &actor.skills);
        // The role is on the actor before the first estimate: a session that
        // starts as `plan` counts plan's role before any turn runs.
        actor.role = Some(status.selection.current());
        status.install_context(
            ContextTracker::new(limits, actor.context_breakdown()),
            actor.system_prompt.clone(),
            Arc::clone(&actor.host.contract),
        );
        let skills = actor.skills.clone();
        if child_parent.is_none() && self.preparation_snapshot.is_none() {
            let session = super::recompose::OpenSession {
                id: session_id,
                editor,
                incarnation,
                selected: selected_model.clone(),
                mcp_tools: mcp_tools.clone(),
            };
            status.install_recomposer(self.recomposer(session, built_with));
        }
        // Installed before the runtime starts, so the first question already finds it.
        if child_parent.is_none() && self.preparation_snapshot.is_none() {
            self.install_permission_review(
                &status,
                &sequencer,
                &session_cancel,
                session_id,
                &workspace,
                actor.review,
            );
        }
        let runtime_task = Arc::new(Mutex::new(Some(runtime::spawn_with_completion(
            session_id,
            actor,
            inbox,
            sequencer.clone(),
            session_cancel.clone(),
            on_turn_end,
            status.clone(),
            completion,
        ))));

        status.watchdog.install_incarnation(incarnation);
        let handle = SessionHandle {
            flows,
            skills,
            publications: Arc::default(),
            incarnation,
            inbox_tx,
            permissions,
            sequencer,
            session_cancel,
            runtime_task,
            actor_id: ROOT_ACTOR_ID.to_string(),
            lifecycle: Lifecycle::Active,
            workspace: workspace.clone(),
            selected: selected_model,
            status,
            parent_session_id: child_parent,
            mcp_tools,
        };
        let sender = SessionSender::new(session_id, handle.clone());
        super::flows::settled(handle.clone(), session_id.to_string()).await;
        // Children never hold a goal, so only a root gets the completion-check watcher.
        if child_parent.is_none() && self.preparation_snapshot.is_none() {
            self.watch_goal_checks(&handle, session_id).await;
        }
        let cancel = handle.session_cancel.clone();
        {
            let _admission = if child_parent.is_none() {
                Some(self.admission_gate.lock().await)
            } else {
                None
            };
            let supervised = child_parent.is_none().then(|| handle.clone());
            self.lock_sessions().insert(session_id, handle);
            // Registered first: an end seen at once still finds its entry.
            if let Some(handle) = supervised {
                self.supervise_runtime(session_id, &handle);
            }
        }
        if child_parent.is_none()
            && let Some(owner) = self.handle(session_id)
        {
            // A server that changed between taking the inventory and registering the
            // session would otherwise wait for its next change.
            owner
                .status
                .refresh_mcp(crate::bus::runtime::mcp_tools::McpRefresh {
                    manager: self.mcp.clone(),
                    installed: owner.mcp_tools.clone(),
                });
        }
        if child_parent.is_none() {
            if let Some(owner) = self.handle(session_id) {
                self.history
                    .drain_permission_mirrors(session_id, owner.sequencer)
                    .await
                    .map_err(ServerError::History)?;
            }
            self.drain_completions(session_id).await;
            if let Some(owner) = self.handle(session_id) {
                owner.status.wake_delivery();
            }
        }
        if let Some(watchdog) = root_watchdog
            && let Some(owner) = self.handle(session_id)
        {
            let mut task = owner
                .status
                .root_supervisor
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !owner.status.watchdog.supervisor_cancel.is_cancelled() {
                *task = watchdog.start(
                    owner.status.clone(),
                    owner.sequencer.clone(),
                    owner.session_cancel.clone(),
                );
            }
        }
        // The host learns of the session once it is routable. A session
        // already closing hands back a subscription that ends at once.
        if child_parent.is_none()
            && let Ok(subscription) = self.subscribe(session_id, None).await
        {
            self.hooks.started(
                StartedSession {
                    id: session_id,
                    editor,
                    workspace,
                    resumed: is_resume,
                    incarnation,
                },
                sender,
                subscription,
                cancel,
            );
        }
        Ok(session_id)
    }
}

/// The second opinion the settings ask for. A word the harness does not know turns the review
/// off, never on: a review nobody asked for would spend the Captain's Instinct calls.
pub(super) fn review_mode(settings: &crate::settings::Settings) -> crate::settings::ReviewMode {
    settings.permissions_review().unwrap_or_else(|error| {
        tracing::warn!("permissions.review ignored, review off: {error}");
        crate::settings::ReviewMode::Off
    })
}

fn child_tool_allowed(tool: &str, child: &AgentDefinition, parent: &AgentDefinition) -> bool {
    let declared = child.tools.get(tool).copied().unwrap_or(true);
    let write_capability = matches!(tool, "write" | "edit" | "bash");
    let parent_ceiling = !write_capability
        || (parent.access != crate::agent::definitions::AgentAccess::ReadOnly
            && parent.id.as_str() != crate::agent::definitions::PLAN);
    let child_access =
        !write_capability || child.access != crate::agent::definitions::AgentAccess::ReadOnly;
    declared
        && parent.tools.get(tool).copied().unwrap_or(true)
        && parent_ceiling
        && child_access
        && !matches!(tool, "ask" | "request_secret" | "task" | "steer_subagent")
}

#[cfg(test)]
mod child_policy_tests {
    use super::*;
    use crate::agent::definitions::{AgentAccess, AgentId, AgentMode, AgentSource};

    fn definition(access: AgentAccess, tools: &[(&str, bool)]) -> AgentDefinition {
        AgentDefinition {
            id: AgentId::parse("agent").unwrap(),
            description: String::new(),
            mode: AgentMode::All,
            prompt: String::new(),
            model: None,
            tools: tools
                .iter()
                .map(|(name, allowed)| ((*name).to_string(), *allowed))
                .collect(),
            access,
            source: AgentSource::Builtin,
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn child_tool_policy_is_intersected_with_definition_and_parent_ceiling() {
        let child = definition(
            AgentAccess::Full,
            &[("read", false), ("grep", false), ("write", true)],
        );
        let build = definition(AgentAccess::Full, &[]);
        let plan = AgentDefinition {
            id: AgentId::parse("plan").unwrap(),
            ..build.clone()
        };
        let readonly_parent = definition(AgentAccess::ReadOnly, &[]);
        let readonly_child = definition(AgentAccess::ReadOnly, &[]);
        for (tool, child, parent, expected) in [
            ("read", &child, &build, false),
            ("grep", &child, &build, false),
            ("glob", &child, &build, true),
            ("write", &child, &build, true),
            ("write", &child, &readonly_parent, false),
            ("bash", &child, &plan, false),
            ("edit", &readonly_child, &build, false),
            ("fetch", &readonly_child, &build, true),
            ("ask", &build, &build, false),
            ("request_secret", &build, &build, false),
            ("task", &build, &build, false),
        ] {
            assert_eq!(child_tool_allowed(tool, child, parent), expected, "{tool}");
        }
    }
}

/// The ids of the primary agents, comma separated, for an error text.
pub(super) fn primary_list(agents: &Agents) -> String {
    agents
        .primary()
        .map(|a| a.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

pub(crate) mod assignment_views;
mod one_shot;
mod resolve;
mod rights;
pub use one_shot::{BoundedTurn, OneShotError, OneShotTurn};
pub use resolve::CLEAR_WORD;
pub use resolve::VariantChoice;
use resolve::VariantStart;
pub(crate) use resolve::exact_variant;

#[cfg(test)]
pub(crate) mod tests;

/// Logs the first scratch directory problem of the process; later ones are the same
/// misconfiguration and would only repeat it.
fn warn_scratch_once(error: &str) {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        tracing::warn!("scratch directory disabled: {error}");
    }
}

/// Creates a scratch directory private to the current user (mode 0700 on Unix) and
/// returns its canonical path.
fn prepare_scratch(path: &std::path::Path) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("scratch directory must be absolute".into());
    }
    std::fs::create_dir_all(path).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    let path = path.canonicalize().map_err(|e| e.to_string())?;
    if !path.is_dir() {
        return Err("scratch path is not a directory".into());
    }
    Ok(path)
}

/// WithNav's configuration directory as scratch candidates are compared with it; `None`
/// when it cannot be resolved, which refuses every scratch directory.
fn scratch_config_root(config_dir: &std::path::Path) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        crate::tools::validate_path(&[PathBuf::from("/")], config_dir).ok()
    }
    // On Windows `/` names the current drive's root: containment in it would fail for a
    // configuration directory on another drive (checkout on D:, profile on C:).
    #[cfg(windows)]
    {
        crate::tools::canonical_path(config_dir).ok()
    }
}

/// The scratch directory to capture. One that contains, or sits inside, WithNav's own
/// configuration would make it writable without the protected check, so it is refused;
/// so is every candidate when the configuration directory could not be resolved.
fn scratch_candidate(
    config_root: Option<&std::path::Path>,
    path: &std::path::Path,
) -> Result<PathBuf, String> {
    const OVERLAP: &str = "scratch overlaps protected config directory";
    let root = config_root.ok_or_else(|| OVERLAP.to_owned())?;
    #[cfg(unix)]
    {
        if root.starts_with(path) || path.starts_with(root) {
            return Err(OVERLAP.into());
        }
        Ok(path.to_path_buf())
    }
    // Windows resolves the candidate first and refuses it when that fails: a fallback
    // spelling could miss the overlap, while creating it later trims a trailing dot onto
    // a directory inside the configuration.
    #[cfg(windows)]
    {
        let path = crate::tools::canonical_path(path).map_err(|error| error.to_string())?;
        if crate::tools::win_path::path_within(root, &path)
            || crate::tools::win_path::path_within(&path, root)
        {
            return Err(OVERLAP.into());
        }
        Ok(path)
    }
}

#[cfg(test)]
mod scratch_candidate_tests {
    use super::*;

    #[test]
    fn scratch_inside_or_around_the_configuration_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("config");
        std::fs::create_dir_all(&config).unwrap();
        let root = scratch_config_root(&config);
        assert!(scratch_candidate(root.as_deref(), &config.join("scratch")).is_err());
        assert!(scratch_candidate(root.as_deref(), tmp.path()).is_err());
        assert!(scratch_candidate(None, &tmp.path().join("elsewhere")).is_err());
        let elsewhere = tmp.path().join("elsewhere");
        assert!(scratch_candidate(root.as_deref(), &elsewhere).is_ok());
    }

    // A short-form ancestor followed by a missing component ending in a dot cannot be
    // resolved; refusing it keeps directory creation from trimming the dot onto a
    // scratch directory inside the configuration.
    #[cfg(windows)]
    #[test]
    fn unresolvable_scratch_under_a_short_config_alias_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path().join("withnav long configuration directory");
        std::fs::create_dir_all(&config).unwrap();
        let Some(short) = crate::tools::win_path::short_alias(&config).filter(|s| s != &config)
        else {
            eprintln!("skipping: the volume does not generate 8.3 short names");
            return;
        };
        let root = scratch_config_root(&config);
        assert!(scratch_candidate(root.as_deref(), &short.join("scratch.")).is_err());
        assert!(scratch_candidate(root.as_deref(), &short.join("scratch")).is_err());
        assert!(!config.join("scratch").exists());
    }
}

/// The session's Instinct layer as the judge compaction asks which old tool
/// outputs still matter, each call recorded; `None` when Instinct is unavailable.
pub(super) fn compaction_decision(
    models_path: Option<&std::path::Path>,
    workspace: &std::path::Path,
    config: &SessionConfig,
    session_id: SessionId,
    cache: Arc<crate::provider::openai::ClientCache>,
) -> Option<Arc<dyn crate::provider::systemone::DecisionModel>> {
    let config_dir = &config.config_dir;
    let (models, _) = crate::provider::config::load_models(models_path, workspace, config_dir)
        .map_err(|error| tracing::warn!(%error, "compaction judge disabled: catalog unavailable"))
        .ok()?;
    let client = crate::provider::layers::available_instinct(&models, config_dir, cache)?;
    use crate::layers::recorded::{Caller, Recorded};
    Some(Recorded::instinct(
        client,
        Caller::Prune,
        session_id,
        &config.data_dir,
    ))
}
