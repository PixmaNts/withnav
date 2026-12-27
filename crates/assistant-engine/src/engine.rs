//! The engine as a host opens it: `engine.db` behind one writer, the ports the host gives to run
//! steps with, and the clock. What the engine reads and writes is in the file of its domain, each
//! with its own `impl Engine`.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use assistant_api::web::Diagnostic;
use assistant_core::time::zone::{OwnerZone, Zone};

use crate::ports::clock::{Clock, SystemClock};
use crate::store::Store;

mod admin;
mod calls;
mod cancel;
mod clock_wake;
mod cron_wake;
mod definitions;
mod delegation;
mod displays;
mod extension_actions;
mod extension_messages;
mod extensions;
mod hand_start;
mod owner_done_wake;
mod pause;
mod persona;
mod proposals;
mod query;
pub(crate) mod reading;
mod reminders;
mod restored;
mod retention;
mod retire;
mod rights;
mod runs;
mod scheduled_tasks;
mod serving;
pub(crate) mod simulation;
mod source;
mod tasks;
mod test_cases;
mod webhook;
mod workflows;

pub use admin::{AdminKeyOutcome, AdminWrite, CatalogueConsent, ReplacementWrite};
pub use assistant_api::web::NewScheduledTask;
pub use calls::{WorkflowCall, WorkflowCallState};
pub use cancel::RunCancelOutcome;
pub use definitions::{
    ALREADY_ACTIVE, MAX_DEFINITION_BYTES, NOT_FOUND, Offered, Proposal, QuestionAnswered,
    UNKNOWN_VERSION,
};
pub use delegation::{
    AgentEnd, AgentStart, AgentTask, AttemptCallOutcome, AutoTaskCounts, AutoTaskLimits,
    AutoTaskWaitReason, DelegatedTask, DelegationEnd, PersonaAutoTaskCounts, PersonaAutoTaskLimits,
    ResolvedAutoTaskLimits,
};
pub use displays::{ChangeKept, KeepDisplay, MAX_KEPT, Rhythm};
pub use hand_start::HandStart;
pub use persona::{NamedUse, PersonaResumed, PersonaRetired, PersonaUse};
pub use reminders::{
    CancelReminder, MAX_ACTIVE as MAX_ACTIVE_REMINDERS, MAX_MINUTES as MAX_REMINDER_MINUTES,
    NewReminder, ReminderCreator,
};
pub use restored::{RestoreSettled, RestoredHome};
pub use retention::RetentionSaved;
pub use retire::{WorkflowRetirementAction, WorkflowRetirementOutcome};
pub use runs::{NoteRun, NoteSubmitted};
pub use scheduled_tasks::{
    CheckedScheduledTask, ClaimedScheduledTask, MAX_ACTIVE_SCHEDULED_TASKS, StopScheduledTask,
};
pub use simulation::{ReplayInputUnavailable, ReplayOutcome};
pub use tasks::{ASK_AGAIN, Edit, Finish, NewTask, TaskEdit, local_today};
pub use test_cases::TestCasesOutcome;
pub use webhook::{WebhookEvent, WebhookProvisioned, WebhookStop};

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// Another process (a running `bosco serve`) holds this engine.db.
    #[error("{0} is in use by another process; stop `bosco serve` on this home first")]
    InUse(String),
    /// The database has another schema than this binary's.
    #[error("{0}")]
    OtherVersion(String),
    /// The database could not be opened or read. The text names the cause, never data.
    #[error("engine store: {0}")]
    Store(String),
    /// A query parameter is not acceptable; one diagnostic per parameter.
    #[error("invalid query")]
    Invalid(Vec<Diagnostic>),
}

impl From<crate::store::StoreError> for EngineError {
    fn from(error: crate::store::StoreError) -> Self {
        match error {
            crate::store::StoreError::InUse(path) => Self::InUse(path.display().to_string()),
            other @ crate::store::StoreError::Version { .. } => {
                Self::OtherVersion(other.to_string())
            }
            other => Self::Store(other.to_string()),
        }
    }
}

/// An open `engine.db`. Cloning shares the one writer thread. While it lives, no other
/// `Engine` (in this or another process) can open the same file: the second gets
/// [`EngineError::InUse`].
///
/// Every read is a short blocking snapshot: an async caller runs it on a blocking thread.
#[derive(Clone)]
pub struct Engine {
    store: Store,
    /// Read inside the writer transaction that needs the time, never before queueing.
    clock: Arc<dyn Clock>,
    /// The owner's zone, shared with every clone ([`Engine::set_owner_zone`]).
    owner_zone: OwnerZone,
    /// The personas the host runs, which a workflow may link to ([`Engine::set_personas`]).
    personas: Arc<RwLock<Vec<String>>>,
    /// Woken when a reminder is created or cancelled, so the reminder worker waits for the right one.
    reminders: Arc<tokio::sync::Notify>,
    /// Woken when a scheduled task is created or stopped, so the host's scheduled task worker waits for the
    /// right one.
    scheduled_tasks: Arc<tokio::sync::Notify>,
    /// The host's MCP tools ([`Engine::set_tools`]); none until the host gives them.
    tools: Arc<RwLock<Option<Arc<dyn crate::ports::tools::PersonaTools>>>>,
    /// The host's administration environment ([`Engine::set_admin_environment`]): the files to
    /// materialise, the credential store, the personas' model choices. None until it gives one.
    admin: Arc<RwLock<Option<Arc<dyn crate::ports::admin::AdminEnvironment>>>>,
    /// Held across one administrative save, from its file installation to its database commit:
    /// two saves interleaving there would leave the files holding the loser's documents while the
    /// database holds the winner's.
    admin_saves: Arc<tokio::sync::Mutex<()>>,
    replacement_undos:
        Arc<tokio::sync::Mutex<std::collections::BTreeMap<String, admin::ReplacementUndo>>>,
    /// The host's N1 transform worker ([`Engine::set_transform_runner`]); none until the host
    /// gives one, so a workflow with a `transform` step is refused until then.
    transforms: Arc<RwLock<Option<Arc<dyn crate::ports::transform::TransformRunner>>>>,
    /// The host's side of extensions, where their data is.
    extensions: Arc<RwLock<Option<Arc<dyn crate::ports::extensions::ExtensionHost>>>>,
    /// Woken when a question is answered, so the clock worker reads the instants waiting again.
    clocks: Arc<tokio::sync::Notify>,
    /// Woken when a question is answered, so the recurring clock worker reads the schedules again.
    crons: Arc<tokio::sync::Notify>,
    /// Woken after recurring occurrences are admitted, so the recurring clock's driver runs them.
    cron_drive: Arc<tokio::sync::Notify>,
    /// Per workflow version, the instant (Unix milliseconds) this process has handled its
    /// occurrences up to: what lets a `skip` schedule stay skipped without a stored record.
    cron_handled: Arc<std::sync::Mutex<std::collections::HashMap<(String, i64), i64>>>,
    /// The host's personas for `agent` steps ([`Engine::set_agents`]); none until it gives them.
    agents: Arc<RwLock<Option<Arc<dyn crate::ports::agents::PersonaAgents>>>>,
    models: Arc<RwLock<Option<Arc<dyn crate::ports::models::Models>>>>,
    /// Woken after the owner's task write commits, so the owner-completion worker drives the
    /// runs that write may have started.
    owner_done: Arc<tokio::sync::Notify>,
    /// Woken after a board write commits that may make a task eligible for an automatic start
    /// or free a bound, so the host's automatic-task loop looks again.
    board_changed: Arc<tokio::sync::Notify>,
    /// The latest test-case reports with their cases, newest last, kept in memory only: a
    /// restart forgets them.
    test_reports: Arc<Mutex<VecDeque<test_cases::KeptTest>>>,
    /// The single slot of a test-case run, for the owner's page and the Coordinator alike.
    test_runs: Arc<tokio::sync::Semaphore>,
    /// Woken after a webhook event is admitted, so the webhook worker drives its run.
    webhook: Arc<tokio::sync::Notify>,
    /// Woken after an ask step's question is answered, so the event-run worker resumes the run (a note
    /// run has no other periodic driver).
    answers: Arc<tokio::sync::Notify>,
    /// Woken after a persona call is admitted, so the event-run worker drives its run at once.
    calls: Arc<tokio::sync::Notify>,
    /// Woken (all waiters) after a drive of call runs, so a caller waiting for its run's end
    /// reads the state again instead of sleeping out its poll interval.
    call_settled: Arc<tokio::sync::Notify>,
    /// The claims a stopped process left, taken back by the startup drain.
    left: Arc<std::sync::Mutex<Vec<(String, i64)>>>,
    /// Woken when the retention setting is saved, so a shorter duration is applied at once.
    retention: Arc<tokio::sync::Notify>,
}

impl Engine {
    /// Open `path`, creating it when absent. A database of another version of Bosco is refused,
    /// never converted.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, EngineError> {
        Self::open_with_clock(path, Arc::new(SystemClock))
    }

    /// [`Engine::open`] with the clock question deadlines and answers are timed by (tests).
    pub fn open_with_clock(
        path: impl AsRef<Path>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, EngineError> {
        let store = Store::open(path)?;
        let left = Arc::new(std::sync::Mutex::new(store.held_claims()?));
        let owner_zone = OwnerZone::default();
        if let Some(name) = store.owner_zone_name()? {
            owner_zone.set(&name);
        }
        Ok(Self {
            store,
            clock,
            owner_zone,
            personas: Arc::new(RwLock::new(Vec::new())),
            reminders: Arc::new(tokio::sync::Notify::new()),
            scheduled_tasks: Arc::new(tokio::sync::Notify::new()),
            tools: Arc::new(RwLock::new(None)),
            agents: Arc::new(RwLock::new(None)),
            models: Arc::new(RwLock::new(None)),
            admin: Arc::new(RwLock::new(None)),
            admin_saves: Arc::new(tokio::sync::Mutex::new(())),
            replacement_undos: Default::default(),
            transforms: Arc::new(RwLock::new(None)),
            extensions: Arc::new(RwLock::new(None)),
            clocks: Arc::new(tokio::sync::Notify::new()),
            crons: Arc::new(tokio::sync::Notify::new()),
            cron_drive: Arc::new(tokio::sync::Notify::new()),
            cron_handled: Arc::default(),
            owner_done: Arc::new(tokio::sync::Notify::new()),
            board_changed: Arc::new(tokio::sync::Notify::new()),
            test_reports: Arc::default(),
            test_runs: Arc::new(tokio::sync::Semaphore::new(1)),
            webhook: Arc::new(tokio::sync::Notify::new()),
            answers: Arc::new(tokio::sync::Notify::new()),
            calls: Arc::new(tokio::sync::Notify::new()),
            call_settled: Arc::new(tokio::sync::Notify::new()),
            retention: Arc::new(tokio::sync::Notify::new()),
            left,
        })
    }

    /// The zone the owner is in: its name and rules. What the host computes for the owner
    /// reads it; an approved schedule keeps the zone written in it.
    #[must_use]
    pub fn owner_zone(&self) -> (&'static str, &'static dyn Zone) {
        self.owner_zone.get()
    }

    /// Change the owner's zone, at once for every clone. It is also kept in `engine.db`, where
    /// the transactions that count a day's runs read it.
    pub async fn set_owner_zone(&self, name: &str) -> Result<(), EngineError> {
        let Some((name, _)) = assistant_core::time::zone::named_zone(name) else {
            return Err(EngineError::Invalid(vec![Diagnostic {
                code: "invalid".into(),
                path: "/timezone".into(),
                step_id: None,
                message: assistant_core::time::cron::CronError::Zone(name.to_owned()).to_string(),
            }]));
        };
        let now = scheduled_tasks::millis(self.clock.now());
        self.store.save_owner_zone(name, now).await?;
        self.owner_zone.set(name);
        self.scheduled_tasks.notify_one();
        Ok(())
    }

    /// Name the personas the host runs: a proposed workflow must link to one of them, checked
    /// again when its question is approved. Every clone of this handle sees the new roster.
    pub fn set_personas<I, S>(&self, ids: I)
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let roster = ids.into_iter().map(Into::into).collect();
        *self.personas.write().unwrap_or_else(|e| e.into_inner()) = roster;
    }

    /// Give the host's MCP tools: what a `tool` step is checked against when a workflow is
    /// proposed and approved, and what it calls. Set before the first drain: until then a
    /// workflow naming a tool is refused and a run reaching a tool step fails without a call.
    /// Every clone of this handle sees them.
    pub fn set_tools(&self, tools: Arc<dyn crate::ports::tools::PersonaTools>) {
        *self.tools.write().unwrap_or_else(|e| e.into_inner()) = Some(tools);
    }

    pub(crate) fn tools(&self) -> Option<Arc<dyn crate::ports::tools::PersonaTools>> {
        self.tools.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Give the host's personas: what an `agent` step is checked against when a workflow is
    /// proposed and approved, and what it runs. Until then a workflow with an agent step is
    /// refused and a run reaching one fails before any model call. Every clone sees them.
    pub fn set_agents(&self, agents: Arc<dyn crate::ports::agents::PersonaAgents>) {
        *self.agents.write().unwrap_or_else(|e| e.into_inner()) = Some(agents);
    }

    pub(crate) fn agents(&self) -> Option<Arc<dyn crate::ports::agents::PersonaAgents>> {
        self.agents
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn set_models(&self, models: Arc<dyn crate::ports::models::Models>) {
        *self.models.write().unwrap_or_else(|e| e.into_inner()) = Some(models);
    }

    fn models(&self) -> Option<Arc<dyn crate::ports::models::Models>> {
        self.models
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Give the host's N1 transform worker: what a `transform` step is checked against when a
    /// workflow is proposed and approved, and what it runs. Until then a workflow with a transform
    /// step is refused, and a run reaching one fails as `transform_unavailable`. Every clone sees
    /// it.
    pub fn set_transform_runner(&self, runner: Arc<dyn crate::ports::transform::TransformRunner>) {
        *self.transforms.write().unwrap_or_else(|e| e.into_inner()) = Some(runner);
    }

    pub(crate) fn transforms(&self) -> Option<Arc<dyn crate::ports::transform::TransformRunner>> {
        self.transforms
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// What the host gave the engine to run steps with now.
    pub(crate) fn ports(&self) -> crate::workers::drive::HostPorts {
        crate::workers::drive::HostPorts {
            tools: self.tools(),
            agents: self.agents(),
            models: self.models(),
            transforms: self.transforms(),
            board_changed: Some(Arc::clone(&self.board_changed)),
            canned: None,
        }
    }

    /// The `engine.db` path this handle opened.
    pub fn database_path(&self) -> &std::path::Path {
        self.store.path()
    }

    /// The engine clock's current time in Unix milliseconds (0 before 1970).
    pub fn current_time_ms(&self) -> i64 {
        self.now_ms()
    }

    /// The engine clock's time in Unix milliseconds (0 before 1970).
    fn now_ms(&self) -> i64 {
        crate::run::clock_ms(self.clock.as_ref()).unwrap_or(0)
    }

    /// The engine clock's time in Unix milliseconds.
    pub(crate) fn clock_now_ms(&self) -> Result<i64, EngineError> {
        crate::run::clock_ms(self.clock.as_ref())
            .map_err(|error| EngineError::Store(format!("run: {error:?}")))
    }

    /// What a definition is checked against of the host now.
    pub(crate) fn host(&self) -> crate::store::definitions::Host {
        crate::store::definitions::Host {
            personas: self.personas(),
            tools: self.tools(),
            agents: self.agents(),
            models: self.models(),
            transforms: self.transforms(),
            decision_model: self.workflow_decision_model(),
        }
    }

    pub(crate) fn personas(&self) -> Vec<String> {
        self.personas
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Wait until this handle's writer closed engine.db and released it (when no clone of the
    /// handle remains), so another `open` finds it free at once.
    pub fn close(self) {
        self.store.close();
    }

    /// The sleep of every worker loop: until `due` (Unix milliseconds) or `changed`, a minute at
    /// most, so a changed wall clock and an expired claim are noticed.
    pub(crate) async fn sleep_until_due(
        &self,
        due: Option<i64>,
        changed: impl Future<Output = ()>,
    ) {
        let latest = self.clock.now() + Duration::from_secs(60);
        let wake = due
            .and_then(assistant_core::time::instant::to_system_time)
            .map_or(latest, |due| due.min(latest));
        tokio::select! {
            () = self.clock.wait_until(wake) => {}
            () = changed => {}
        }
    }
}

#[cfg(test)]
mod tests;
