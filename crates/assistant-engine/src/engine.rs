//! The engine as a host sees it: open `engine.db`, then read tasks, cards, workflows and runs as
//! the web API's bodies, create a task for a persona the host authenticated ([`tasks`]), propose
//! a new workflow and answer its card ([`definitions`]). Nothing here starts an effect or hands
//! out a permit.

use crate::store::definitions::{hands, other_reader, other_reader_words};
use std::collections::VecDeque;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime};

use time::OffsetDateTime;

use assistant_api::web::{
    CapHit, CardItem, CardQuery, ClockWake, CronWake, DEFAULT_LIMIT, Diagnostic, FinishedRun,
    KindRef, MAX_LIMIT, Outages, OwnerDoneWake, Page, PathStep, RunDetail, RunItem, RunQuery,
    SeenSet, SourceOutage, StalledRun, TaskDetail, TaskItem, TaskQuery, WorkflowDefinition,
    WorkflowDetail, WorkflowItem, WorkflowQuery,
};
use assistant_core::execution::RunState;
use assistant_core::time::{
    quiet::{DEFAULT, QuietHours},
    zone::{OwnerZone, Zone},
};

use crate::cards::CardRules;
use crate::history::projection;
use crate::ports::clock::{Clock, SystemClock};
use crate::store::{
    Store,
    views::{CardFilter, TaskFilter},
    workflow_views::{RunFilter, WorkflowFilter, WorkflowRow},
};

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
mod missions;
mod owner_done_wake;
mod persona;
pub(crate) mod reading;
mod restored;
mod retention;
mod retire;
mod rights;
mod runs;
pub(crate) mod simulation;
mod source;
mod tasks;
mod test_cases;
mod timers;
mod webhook;
mod workflows;

pub use admin::{AdminKeyOutcome, AdminWrite, CatalogueConsent, ImportOutcome, ReplacementWrite};
pub use calls::{WorkflowCall, WorkflowCallState};
pub use cancel::RunCancelOutcome;
pub use definitions::{
    ALREADY_ACTIVE, CardAnswered, MAX_DEFINITION_BYTES, NOT_FOUND, Proposal, UNKNOWN_VERSION,
};
pub use delegation::{
    AgentEnd, AgentStart, AgentState, AgentTask, AttemptCallOutcome, AutoTaskCounts,
    AutoTaskLimits, AutoTaskWaitReason, DelegatedTask, DelegationEnd, PersonaAutoTaskCounts,
    PersonaAutoTaskLimits, ResolvedAutoTaskLimits,
};
pub use displays::{ChangeKept, KeepDisplay, MAX_KEPT, Rhythm};
pub use hand_start::HandStart;
pub use missions::{CheckedMission, ClaimedMission, MAX_ACTIVE_MISSIONS, NewMission, StopMission};
pub use persona::{NamedUse, PersonaResumed, PersonaRetired, PersonaUse};
pub use restored::{RestoreSettled, RestoredHome, restored_position};
pub use retention::{ClockConfirmed, RetentionSaved};
pub use retire::{WorkflowRetirementAction, WorkflowRetirementOutcome};
pub use runs::{InvoiceSubmitted, NoteRun, NoteSubmitted};
pub use simulation::{
    ReplayEventOutcome, ReplayEventReport, ReplayInputUnavailable, ReplayOutcome,
    ReplayOutputEffect, ReplayPartialReason, ReplayReport, ReplaySeenEffect, ReplayTaskEffect,
    ReplayTaskEffectKind,
};
pub use tasks::{ASK_AGAIN, Edit, Finish, NewTask, TaskEdit, local_today};
pub use test_cases::TestCasesOutcome;
pub use timers::{
    CancelTimer, MAX_ACTIVE as MAX_ACTIVE_TIMERS, MAX_MINUTES as MAX_TIMER_MINUTES, NewTimer,
    TimerCreator,
};
pub use webhook::pause::{WorkflowPauseAction, WorkflowPauseOutcome};
pub use webhook::{WebhookEvent, WebhookProvisioned, WebhookStop};

/// The most nodes a run detail lists; a longer path is marked truncated.
const PATH_LIMIT: usize = 200;
/// How long a running run's expired claim must stay untaken before it is reported as stalled.
const STALLED_CLAIM_MS: i64 = 5 * 60 * 1000;

const TASK_STATES: &[&str] = &[
    "todo",
    "running",
    "waiting",
    "blocked",
    "done",
    "failure",
    "cancelled",
];
const CARD_STATES: &[&str] = &["pending", "approved", "refused", "expired", "withdrawn"];
const RUN_STATES: &[(&str, RunState)] = &[
    ("held", RunState::Held),
    ("queued", RunState::Queued),
    ("running", RunState::Running),
    ("waiting", RunState::Waiting),
    ("succeeded", RunState::Succeeded),
    ("failed", RunState::Failed),
    ("timed_out", RunState::TimedOut),
    ("stopped", RunState::Stopped),
    ("cancelled", RunState::Cancelled),
];

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    /// Another process (a running `bosco serve`) holds this engine.db.
    #[error("{0} is in use by another process; stop `bosco serve` on this home first")]
    InUse(String),
    /// Demonstration data goes only into a home marked as a demo home.
    #[error("{0} is not a demo home: its demo marker is missing")]
    NotDemo(String),
    /// The database could not be opened, upgraded or read. The text names the cause, never data.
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
            // SQLite's own words can name something else: « disk I/O error ».
            other if other.disk_full() => Self::Store(format!("the disk is full ({other})")),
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
    /// Card deadlines: one hour, later when created in quiet hours on the owner's clock.
    /// Read through [`Engine::rules`]; the quiet hours change with the owner's settings.
    rules: Arc<std::sync::RwLock<CardRules>>,
    /// The owner's zone, shared with `rules` and every clone ([`Engine::set_owner_zone`]).
    owner_zone: OwnerZone,
    /// The personas the host runs, which a workflow may link to ([`Engine::set_personas`]).
    personas: Arc<RwLock<Vec<String>>>,
    /// Woken when a timer is created or cancelled, so the timer worker waits for the right one.
    timers: Arc<tokio::sync::Notify>,
    /// Woken when a mission is created or stopped, so the host's mission worker waits for the
    /// right one.
    missions: Arc<tokio::sync::Notify>,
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
    /// Woken when a card is answered, so the clock worker reads the instants waiting again.
    clocks: Arc<tokio::sync::Notify>,
    /// Woken when a card is answered, so the recurring clock worker reads the schedules again.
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
    /// Woken after an ask step's card is answered, so the event-run worker resumes the run (a note
    /// or demonstration run has no other periodic driver).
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
    /// The clock as the purge reads it, to erase nothing on a date that cannot be right.
    clock_watch: Arc<crate::store::retention::ClockWatch>,
    /// Signs workflow pause previews; drawn at open and never stored, so a restart voids them.
    /// `None` when no random source answered: only pause operations are then refused.
    pause_key: Option<Arc<crate::store::webhook::pause::PauseKey>>,
}

impl Engine {
    /// Open `path`, creating it or upgrading it to the latest schema first (with a backup of the
    /// previous version). A database from a newer engine is refused.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, EngineError> {
        Self::open_with_quiet_hours(path, DEFAULT)
    }

    /// [`Engine::open`] with the configured quiet hours card deadlines follow.
    pub fn open_with_quiet_hours(
        path: impl AsRef<Path>,
        quiet: QuietHours,
    ) -> Result<Self, EngineError> {
        Self::open_with_clock_and_quiet(path, Arc::new(SystemClock), quiet)
    }

    /// [`Engine::open`] with the clock card deadlines and answers are timed by (tests).
    pub fn open_with_clock(
        path: impl AsRef<Path>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, EngineError> {
        Self::open_with_random(path, clock, getrandom::getrandom)
    }

    /// [`Engine::open`] with the clock and the quiet hours card deadlines follow (tests).
    pub fn open_with_clock_and_quiet(
        path: impl AsRef<Path>,
        clock: Arc<dyn Clock>,
        quiet: QuietHours,
    ) -> Result<Self, EngineError> {
        Self::open_with_quiet_random(path, clock, quiet, getrandom::getrandom)
    }

    /// [`Engine::open_with_clock`] drawing the pause key from `random`, a failing source in tests.
    fn open_with_random(
        path: impl AsRef<Path>,
        clock: Arc<dyn Clock>,
        random: crate::store::webhook::pause::Random,
    ) -> Result<Self, EngineError> {
        Self::open_with_quiet_random(path, clock, DEFAULT, random)
    }

    /// Opens with the rules and draws the pause key from `random`.
    fn open_with_quiet_random(
        path: impl AsRef<Path>,
        clock: Arc<dyn Clock>,
        quiet: QuietHours,
        random: crate::store::webhook::pause::Random,
    ) -> Result<Self, EngineError> {
        let pause_key = crate::store::webhook::pause::PauseKey::generate(random).map(Arc::new);
        if pause_key.is_none() {
            tracing::error!("no random source: workflow pause is unavailable until a restart");
        }
        let store = Store::open(path)?;
        let left = Arc::new(std::sync::Mutex::new(store.held_claims()?));
        let owner_zone = OwnerZone::default();
        if let Some(name) = store.owner_zone_name()? {
            owner_zone.set(&name);
        }
        Ok(Self {
            store,
            clock_watch: Arc::new(crate::store::retention::ClockWatch::new(clock.clone())),
            clock,
            rules: Arc::new(std::sync::RwLock::new(CardRules {
                quiet,
                zone: Arc::new(owner_zone.clone()),
            })),
            owner_zone,
            personas: Arc::new(RwLock::new(Vec::new())),
            timers: Arc::new(tokio::sync::Notify::new()),
            missions: Arc::new(tokio::sync::Notify::new()),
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
            pause_key,
        })
    }

    /// The zone the owner is in: its name and rules. What the host computes for the owner
    /// reads it; an approved schedule keeps the zone written in it.
    #[must_use]
    pub fn owner_zone(&self) -> (&'static str, &'static dyn Zone) {
        self.owner_zone.get()
    }

    /// The model `persona` answers with now; `None` when the host cannot tell.
    pub fn persona_model(&self, persona: &str) -> Option<assistant_core::extension::ModelNow> {
        let agents = self
            .agents
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        agents?.model(persona)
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
        let now = missions::millis(self.clock.now());
        self.store.save_owner_zone(name, now).await?;
        self.owner_zone.set(name);
        self.missions.notify_one();
        Ok(())
    }

    /// The rules new cards are timed by now.
    pub(crate) fn rules(&self) -> CardRules {
        self.rules.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The quiet hours in effect.
    pub fn quiet_hours(&self) -> QuietHours {
        self.rules().quiet
    }

    /// Times the cards created from now on by `quiet`: the owner saved other hours.
    pub fn set_quiet_hours(&self, quiet: QuietHours) {
        self.rules.write().unwrap_or_else(|e| e.into_inner()).quiet = quiet;
    }

    /// Name the personas the host runs: a proposed workflow must link to one of them, checked
    /// again when its card is approved. Every clone of this handle sees the new roster.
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

    /// What a definition is checked against of the host now.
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

    /// Wakes the host's automatic-task loop after a board write that may have made a task
    /// eligible or freed a bound. One permit is kept while nobody waits, so a change made
    /// during a pass is not lost.
    pub fn notify_board_changed(&self) {
        self.board_changed.notify_one();
    }

    /// Waits until a board write may have made a task eligible or freed a bound, or 30 seconds
    /// passed, whichever comes first, so a missed wake is still checked promptly.
    pub async fn wait_for_board_change(&self) {
        const MAX_SLEEP: Duration = Duration::from_secs(30);
        let changed = self.board_changed.notified();
        let wake = self.clock.now() + MAX_SLEEP;
        tokio::select! {
            () = self.clock.wait_until(wake) => {}
            () = changed => {}
        }
    }

    /// Tasks, newest first, filtered by equality on state, assignee and category.
    pub fn tasks(&self, query: &TaskQuery) -> Result<Page<TaskItem>, EngineError> {
        let mut errors = Vec::new();
        let state = query.state.clone();
        if let Some(state) = &state
            && !TASK_STATES.contains(&state.as_str())
        {
            errors.push(diagnostic("state", "unknown task state"));
        }
        let assignee = match query.assignee.as_deref() {
            None => None,
            Some("owner") => Some(("owner".to_owned(), None)),
            Some("unassigned") => Some(("unassigned".to_owned(), None)),
            Some(other) => match other.strip_prefix("persona:") {
                Some(id) if !id.is_empty() => Some(("persona".to_owned(), Some(id.to_owned()))),
                _ => {
                    errors.push(diagnostic(
                        "assignee",
                        "expected owner, unassigned or persona:<id>",
                    ));
                    None
                }
            },
        };
        if query.category.as_deref() == Some("") {
            errors.push(diagnostic("category", "empty category"));
        }
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        Ok(self.store.task_page(TaskFilter {
            state,
            assignee,
            category: query.category.clone(),
            after,
            limit,
        })?)
    }

    pub fn task(&self, id: &str) -> Result<Option<TaskDetail>, EngineError> {
        Ok(self.store.task_detail(id.to_owned())?)
    }

    /// Cards, newest first, filtered by state.
    pub fn cards(&self, query: &CardQuery) -> Result<Page<CardItem>, EngineError> {
        let mut errors = Vec::new();
        if let Some(state) = &query.state
            && !CARD_STATES.contains(&state.as_str())
        {
            errors.push(diagnostic("state", "unknown card state"));
        }
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        let page = self.store.card_page(CardFilter {
            state: query.state.clone(),
            after,
            limit,
        })?;
        let mut items: Vec<CardItem> = page
            .items
            .into_iter()
            .map(|record| self.with_test_report(definitions::render(record)))
            .collect();
        self.complete(&mut items)?;
        Ok(Page {
            items,
            next_cursor: page.next_cursor,
            watermark: page.watermark,
        })
    }

    pub fn card(&self, id: &str) -> Result<Option<CardItem>, EngineError> {
        let Some(record) = self.store.card_detail(id.to_owned())? else {
            return Ok(None);
        };
        let mut card = self.with_test_report(definitions::render(record));
        self.complete(std::slice::from_mut(&mut card))?;
        Ok(Some(card))
    }

    /// Workflows, newest first, each with the sentence of its active version.
    pub fn workflows(&self, query: &WorkflowQuery) -> Result<Page<WorkflowItem>, EngineError> {
        let mut errors = Vec::new();
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        let page = self.store.workflow_page(WorkflowFilter { after, limit })?;
        let now_ms = self.now_ms();
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|row| workflow(row, now_ms).item)
                .collect(),
            next_cursor: page.next_cursor,
            watermark: page.watermark,
        })
    }

    /// The models that read `persona`'s data in the workflows in service it owns or may call:
    /// each workflow and the model, `decide` steps and other personas' steps.
    pub fn workflow_readers(&self, persona: &str) -> Result<Vec<(String, String)>, EngineError> {
        let (workflows, agents) = (self.workflows_by_id()?, self.agents());
        let model_of = |persona: &str| agents.as_ref()?.model_name(persona);
        let mut found = std::collections::BTreeSet::new();
        for (id, definition) in &workflows {
            let callable = definition["callable"]["allow"]
                .as_array()
                .is_some_and(|allowed| allowed.iter().any(|caller| caller == persona));
            if definition["persona"] != persona && !callable {
                continue;
            }
            for (_, _, model) in hands(definition, persona, &workflows, &model_of) {
                found.insert((id.clone(), model));
            }
        }
        Ok(found.into_iter().collect())
    }

    /// Why `caller`, restricted to its model, cannot hand its data to the workflow `id`.
    pub fn refused_reader(&self, caller: &str, id: &str) -> Result<Option<String>, EngineError> {
        let Some(agents) = self.agents() else {
            return Ok(None);
        };
        let Some(only) = agents.only_model(caller) else {
            return Ok(None);
        };
        let workflows = self.workflows_by_id()?;
        Ok(workflows.get(id).and_then(|definition| {
            other_reader(definition, caller, &only, &workflows, &|persona| {
                agents.kept_to(persona)
            })
            .map(|(_, model)| other_reader_words(caller, &only, &model))
        }))
    }

    /// Why `from`, restricted to its model, cannot hand its own text to the persona `to`.
    pub fn refused_handover(&self, from: &str, to: &str) -> Option<String> {
        let agents = self.agents()?;
        let only = agents.only_model(from)?;
        if agents.only_model(to).as_deref() == Some(only.as_str()) {
            return None;
        }
        let why = match agents.model_name(to) {
            Some(theirs) if theirs == only => format!(
                "« {to} » peut confier ce qu’il lit à d’autres modèles : activez « N’utiliser \
                 que ce modèle » sur sa page"
            ),
            theirs => format!(
                "« {to} » lit avec {}",
                theirs.as_deref().unwrap_or("un autre modèle")
            ),
        };
        Some(format!(
            "« {from} » n’est lu que par son modèle ({only}) : {why}. Rien ne lui est envoyé ; le \
             propriétaire peut lui confier ce travail lui-même depuis la page."
        ))
    }

    pub(crate) fn workflows_by_id(
        &self,
    ) -> Result<std::collections::BTreeMap<String, serde_json::Value>, EngineError> {
        Ok(self
            .store
            .active_workflows()?
            .into_iter()
            .filter_map(|found| Some((found["id"].as_str()?.to_owned(), found)))
            .collect())
    }

    /// Why the version in service of the workflow `id` cannot run now: the first of its steps
    /// whose extension no longer offers the tool it was written for.
    fn unfit_of(&self, id: &str) -> Result<Option<String>, EngineError> {
        let tools = self.tools.read().unwrap_or_else(|e| e.into_inner()).clone();
        let Some(tools) = tools else {
            return Ok(None);
        };
        let Some(definition) = self.store.active_workflow(id.to_owned())? else {
            return Ok(None);
        };
        Ok(
            assistant_core::definitions::blocks::all(&definition["steps"])
                .into_iter()
                .filter_map(|step| step.get("tool"))
                .find_map(|tool| tools.unfit(tool)),
        )
    }

    /// One workflow with the graph and declared outputs of its active version and its cross-run
    /// memory summary.
    pub fn workflow(&self, id: &str) -> Result<Option<WorkflowDetail>, EngineError> {
        let now_ms = self.now_ms();
        let Some(mut detail) = self
            .store
            .workflow_detail(id.to_owned())?
            .map(|row| workflow(row, now_ms))
        else {
            return Ok(None);
        };
        detail.problem = self.unfit_of(id)?;
        detail.seen = self
            .store
            .seen_summary(id.to_owned())?
            .into_iter()
            .map(|entry| SeenSet {
                set: entry.set,
                count: entry.count,
                last_key: entry.last_key,
            })
            .collect();
        Ok(Some(detail))
    }

    /// One workflow's active version as stored, with its persona: `None` when the workflow is
    /// unknown, has no active version, or its stored record does not read back as the canonical
    /// JSON object its hash names (a malformed or legacy record), so nothing partial is shown.
    pub fn workflow_definition(&self, id: &str) -> Result<Option<WorkflowDefinition>, EngineError> {
        let Some(row) = self.store.workflow_detail(id.to_owned())? else {
            return Ok(None);
        };
        let (Some(version), Some((hash, text))) = (row.active_version, row.definition) else {
            return Ok(None);
        };
        let Ok(definition @ serde_json::Value::Object(_)) =
            serde_json::from_str::<serde_json::Value>(&text)
        else {
            return Ok(None);
        };
        let canonical = crate::store::demo::StoredDefinition::of(&row.id, &definition).ok();
        if version == 0 || canonical.is_none_or(|stored| stored.hash != hash || stored.text != text)
        {
            return Ok(None);
        }
        let Some(persona) = row
            .persona
            .or_else(|| definition["persona"].as_str().map(str::to_owned))
        else {
            return Ok(None);
        };
        Ok(Some(WorkflowDefinition {
            definition,
            persona,
            version,
        }))
    }

    /// Runs, newest first, filtered by equality on workflow and state.
    pub fn runs(&self, query: &RunQuery) -> Result<Page<RunItem>, EngineError> {
        let mut errors = Vec::new();
        if query.workflow.as_deref() == Some("") {
            errors.push(diagnostic("workflow", "empty workflow id"));
        }
        if let Some(state) = &query.state
            && !RUN_STATES.iter().any(|(name, _)| name == state)
        {
            errors.push(diagnostic("state", "unknown run state"));
        }
        let after = cursor(query.cursor.as_deref(), &mut errors);
        let limit = limit(query.limit, &mut errors);
        if !errors.is_empty() {
            return Err(EngineError::Invalid(errors));
        }
        Ok(self.store.run_page(RunFilter {
            workflow: query.workflow.clone(),
            state: query.state.clone(),
            after,
            limit,
            stalled_before: self.now_ms() - STALLED_CLAIM_MS,
        })?)
    }

    /// Running runs whose claim expired more than five minutes ago, or that have no claim at
    /// all (the run table allows a running row with both claim columns NULL), ordered by claim
    /// expiry then id. A waiting run is never returned.
    pub fn stalled_runs(&self) -> Result<Vec<StalledRun>, EngineError> {
        Ok(self.store.stalled_runs(self.now_ms() - STALLED_CLAIM_MS)?)
    }

    /// What does not answer now: the enabled workflows whose last finished run met an outside
    /// service that did not answer, and [`Engine::source_outages`].
    pub fn outages(&self) -> Result<Outages, EngineError> {
        Ok(Outages {
            workflows: self.store.workflow_outages()?,
            sources: self.source_outages()?,
        })
    }

    /// The HTTP input sources in service that failed their last three checks or more, by id.
    pub fn source_outages(&self) -> Result<Vec<SourceOutage>, EngineError> {
        Ok(self.store.source_outages()?)
    }

    /// Workflows whose daily cap stopped something, by workflow then day.
    pub fn cap_hits(&self) -> Result<Vec<CapHit>, EngineError> {
        Ok(self.store.cap_hits()?)
    }

    /// Terminal runs (`succeeded`, `failed`, `timed_out`, `stopped` or `cancelled`) whose
    /// finished sequence is past `sequence`, oldest finish first, at most `limit` (1 to 500);
    /// `None` reads from the oldest. A run that has not finished has no sequence and is absent.
    pub fn finished_runs_after(
        &self,
        sequence: Option<i64>,
        limit: u32,
    ) -> Result<Vec<FinishedRun>, EngineError> {
        if !(1..=500).contains(&limit) {
            return Err(EngineError::Invalid(vec![diagnostic(
                "limit",
                "between 1 and 500",
            )]));
        }
        Ok(self.store.finished_runs_after(sequence, limit)?)
    }

    /// The highest finished sequence in the store, or `None` when no run has finished.
    pub fn latest_finished_sequence(&self) -> Result<Option<i64>, EngineError> {
        Ok(self.store.latest_finished_sequence()?)
    }

    /// One run: its path and numeric usage in commit order, its outputs and its effects.
    pub fn run(&self, id: &str) -> Result<Option<RunDetail>, EngineError> {
        // One node past the bound, so the projection can say the path was cut.
        let Some(record) = self.store.run_detail(
            id.to_owned(),
            PATH_LIMIT + 1,
            self.now_ms() - STALLED_CLAIM_MS,
        )?
        else {
            return Ok(None);
        };
        let state = RUN_STATES
            .iter()
            .find(|(name, _)| *name == record.item.state)
            .map(|(_, state)| *state)
            .ok_or_else(|| EngineError::Store("a run has an unknown state".into()))?;
        let history = projection::project(state, record.nodes, PATH_LIMIT);
        let right_withdrawn = self.store.run_withdrawn_right(id.to_owned())?;
        Ok(Some(RunDetail {
            right_withdrawn,
            item: record.item,
            path: history
                .nodes
                .into_iter()
                .map(|node| PathStep {
                    node_id: node.node_id,
                    iteration: node.iteration,
                    duration_ms: node.duration_ms,
                    usage: node.usage,
                    decision: node.decision,
                    failure: node.failure,
                    nothing_found: node.nothing_found,
                })
                .collect(),
            truncated: history.truncated,
            outputs: record.outputs,
            effects: record.effects,
        }))
    }
}

/// A workflow row as the API shows it, at `now_ms`; a definition that does not parse shows no
/// sentence or graph.
fn workflow(row: WorkflowRow, now_ms: i64) -> WorkflowDetail {
    let parsed = row.definition.as_ref().and_then(|(hash, text)| {
        serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .map(|definition| (hash.clone(), definition))
    });
    let cron = parsed
        .as_ref()
        .and_then(|(_, definition)| cron_wake(&row, definition, now_ms));
    let subscriptions: Vec<KindRef> = row
        .subscriptions
        .into_iter()
        .map(|(kind, version)| KindRef { kind, version })
        .collect();
    let retired = row.state == "disabled";
    WorkflowDetail {
        problem: None,
        item: WorkflowItem {
            id: row.id,
            state: row.state,
            mode: row.mode,
            active_version: row.active_version,
            sentence: parsed
                .as_ref()
                .map(|(_, definition)| workflows::sentence(definition, &subscriptions)),
            subscriptions: subscriptions.clone(),
            failure_streak: row.failure_streak,
            persona: row.persona,
            clock: parsed
                .as_ref()
                .and_then(|(_, definition)| {
                    assistant_core::definitions::validator::clock_instant(definition)
                })
                .map(|(at, at_ms)| {
                    let (run_id, run_state) = row.clock_run.clone().unzip();
                    // A passed instant never runs once skipped, nor on a retired workflow's
                    // return.
                    let skipped = row.clock_skipped || retired;
                    let state = match (&run_id, at_ms <= now_ms) {
                        (Some(_), _) => "started",
                        (None, true) if skipped => "skipped",
                        (None, true) => "due",
                        (None, false) => "scheduled",
                    };
                    ClockWake {
                        at,
                        state: state.into(),
                        run_id,
                        run_state,
                    }
                }),
            cron,
            owner_done: parsed
                .as_ref()
                .and_then(|(_, definition)| {
                    assistant_core::definitions::validator::owner_done_binding(definition)
                })
                .map(|(task_id, revision)| {
                    let (run_id, run_state) = row.owner_done_run.clone().unzip();
                    let state = match (&run_id, row.owner_done_pending) {
                        (Some(_), _) => "started",
                        (None, Some(true)) => "pending",
                        (None, _) => "stale",
                    };
                    OwnerDoneWake {
                        task_id,
                        revision,
                        state: state.into(),
                        run_id,
                        run_state,
                    }
                }),
        },
        definition_hash: parsed.as_ref().map(|(hash, _)| hash.clone()),
        graph: parsed
            .as_ref()
            .map(|(_, definition)| workflows::graph(definition, &subscriptions)),
        outputs: parsed
            .as_ref()
            .map(|(_, definition)| workflows::outputs(definition))
            .unwrap_or_default(),
        seen: Vec::new(),
    }
}

/// The recurring schedule of `row`'s active version and where it stands at `now_ms`. Occurrences
/// wait only while the workflow is disabled or its persona paused; an enabled workflow's are
/// taken by the worker within a minute, so they are never reported as waiting.
fn cron_wake(row: &WorkflowRow, definition: &serde_json::Value, now_ms: i64) -> Option<CronWake> {
    use assistant_core::time::cron::{MAX_CATCH_UP, occurrence_text, policy_name};
    let schedule = assistant_core::definitions::validator::cron_schedule(definition)?;
    let version = i64::try_from(row.active_version?).ok()?;
    let at = |ms: i64| OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok();
    let now = at(now_ms)?;
    let last = row
        .cron_last_event
        .as_deref()
        .and_then(|id| crate::cron::occurrence_of(id, &row.id, version));
    let since_ms = [
        row.cron_activated_ms,
        last.map(|last| last.unix_timestamp() * 1_000),
        row.cron_skipped_through_ms,
    ]
    .into_iter()
    .flatten()
    .max();
    // Nothing waits for a retired workflow: what passes meanwhile is never caught up.
    let retired = row.state == "disabled";
    let held = !retired && (row.state != "enabled" || row.persona_paused);
    let waiting = match since_ms.and_then(at) {
        Some(since) if held => schedule
            .cron
            .firings_after(since, schedule.zone)
            .map_while(Result::ok)
            .take_while(|occurrence| *occurrence <= now)
            .take(MAX_CATCH_UP + 1)
            .count() as u64,
        _ => 0,
    };
    let (last_run_id, last_run_state) = row.cron_last_run.clone().unzip();
    Some(CronWake {
        expression: schedule.cron.text(),
        timezone: schedule.timezone.into(),
        catch_up: policy_name(schedule.catch_up).into(),
        schedule: crate::cron::describe(&schedule.cron),
        next: schedule
            .cron
            .next_after(now, schedule.zone)
            .ok()
            .flatten()
            .filter(|_| !retired)
            .map(occurrence_text),
        state: if waiting > 0 { "due" } else { "scheduled" }.into(),
        waiting,
        last: last.map(occurrence_text),
        last_run_id,
        last_run_state,
    })
}

/// `<prefix>-` and 16 hex digits drawn from the process's random hash keys, the clock and a
/// counter, so two ids drawn in the same instant still differ.
pub(crate) fn fresh_id(prefix: &str, now: SystemTime) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(
        now.duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default(),
    );
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    format!("{prefix}-{:016x}", hasher.finish())
}

fn diagnostic(path: &str, message: &str) -> Diagnostic {
    Diagnostic {
        code: "invalid_query".into(),
        path: path.into(),
        step_id: None,
        message: message.into(),
    }
}

/// A cursor is the `next_cursor` of an earlier page; clients never build one.
fn cursor(text: Option<&str>, errors: &mut Vec<Diagnostic>) -> Option<i64> {
    let text = text?;
    match text.parse::<i64>() {
        Ok(sequence) if sequence > 0 && text == sequence.to_string() => Some(sequence),
        _ => {
            errors.push(diagnostic("cursor", "not a cursor this server returned"));
            None
        }
    }
}

fn limit(limit: Option<u32>, errors: &mut Vec<Diagnostic>) -> u32 {
    match limit {
        None => DEFAULT_LIMIT,
        Some(limit) if (1..=MAX_LIMIT).contains(&limit) => limit,
        Some(_) => {
            errors.push(diagnostic("limit", "between 1 and 200"));
            DEFAULT_LIMIT
        }
    }
}

#[cfg(test)]
mod tests;
