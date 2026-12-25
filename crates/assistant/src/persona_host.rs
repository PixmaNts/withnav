//! The persona runtime: one session service per conversational persona, each started over that
//! persona's own composition (contract, agent, tool ceiling) and its own conversation database.
//!
//! A service applies one composition to every session it creates or resumes, children included,
//! so keeping the personas in separate services is what stops one persona's contract or tools
//! from reaching another's sessions: when the Coordinator's conversation runs, nothing of Budget's
//! composition is loaded into it, and the reverse. The harness has no per-session composition.
//!
//! Per persona: the composition, from its definition in the owner's roster
//! ([`crate::personas::Roster`]: its grants are its tool ceiling), its working root, the shipped
//! skills under `<personas_dir>/<id>/.agents/skills` (the only skill folder its sessions'
//! discovery is given), its conversation database `<data>/personas/<id>.db` and the MCP servers
//! its grants name (`persona_mcp`, reached as `config/persona-mcp.json` declares them;
//! `config.json`'s `mcp` is never started). Shared: `config.json`, the
//! permission rules and skill validations of `data/withnav.db`, secrets and memory.
//!
//! A conversation is reached in its persona's root. A root moved from the page takes its
//! conversations with it; one moved by hand (the definition's `root`, or `persona_roots` in
//! `bosco.json`, read at a start) leaves them in the database, neither listed nor resumable, since
//! a resumed session would work in the old folder.
//!
//! The owner's words enter a persona session only as [`OwnerText`], which the crate builds after
//! authenticating the channel (the HTTP API's bearer or paired cookie, the Telegram owner and
//! group check). The text is then sent with the harness's owner source, the only one the model
//! sees as the owner's.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use assistant_core::definitions::validator::AGENT_MCP_TOOL_PREFIX;
use assistant_engine::ports::agents::{AgentCallObserver, AgentCallOutcome, BoundedAgentRequest};
use assistant_engine::{AutoTaskLimits, Engine, PersonaAutoTaskLimits};
use withnav_client_api::command::ContentBlock;
use withnav_harness::agent::actor::AgentActor;
use withnav_harness::agent::definitions::{AgentAccess, AgentDefinition, AgentId, Agents};
use withnav_harness::agent::host::{BoundedCallObserver, CallRecord, HostComposition};
use withnav_harness::agent::instructions::RulesRoots;
use withnav_harness::error::ServerError;
use withnav_harness::provider::config::ModelsConfig;
use withnav_harness::provider::openai::{ClientCache, Gate, Reader};
use withnav_harness::session::{
    BoundedTurn, OneShotError, OneShotTurn, Service, SessionConfig, SessionHooks, SessionId,
    StartedSession,
};
use withnav_harness::tools::ToolStatus;

use crate::dirs::AssistantDirs;
use crate::grants::{Confinement, PersonaGrants, Presence};
use crate::host::{HostError, PermissionAsk, answer_and_wait, send_content_and_wait};
use crate::persona_mcp::PersonaService;
use crate::personas::{Persona, Roster};

/// The harness source the owner's authenticated words carry. The harness knows no Telegram
/// source; the channel itself is recorded on the stored message, not in the session.
const OWNER_SOURCE: &str = "user:http";

/// Records a step's calls. The flag is raised by a tool of the step whose call may have been done
/// with no usable answer; the calls of a turn run one after the other.
struct WorkflowObserver<'a>(&'a dyn AgentCallObserver, &'a AtomicBool);

impl BoundedCallObserver for WorkflowObserver<'_> {
    fn may_ask(&self) -> CallRecord<'_> {
        self.0.may_ask()
    }

    fn answer_retries(&self) -> usize {
        self.0.answer_retries()
    }

    fn answer_fault(&self, answer: &str) -> Option<String> {
        self.0.answer_fault(answer)
    }

    fn dispatched<'a>(&'a self, id: &'a str, tool: &'a str) -> CallRecord<'a> {
        self.0.dispatched(id, tool)
    }

    fn settled<'a>(&'a self, id: &'a str, tool: &'a str, status: ToolStatus) -> CallRecord<'a> {
        self.0.settled(
            id,
            tool,
            match status {
                _ if self.1.swap(false, Ordering::SeqCst) => AgentCallOutcome::Unknown,
                ToolStatus::Ok => AgentCallOutcome::Ok,
                ToolStatus::Error => AgentCallOutcome::Error,
                ToolStatus::Denied => AgentCallOutcome::Denied,
                ToolStatus::Interrupted => AgentCallOutcome::Interrupted,
            },
        )
    }
}

/// A turn whose tools touch nothing outside it: there is nothing to record.
struct Unrecorded;

impl BoundedCallObserver for Unrecorded {
    fn dispatched<'a>(&'a self, _: &'a str, _: &'a str) -> CallRecord<'a> {
        Box::pin(std::future::ready(true))
    }

    fn settled<'a>(&'a self, _: &'a str, _: &'a str, _: ToolStatus) -> CallRecord<'a> {
        Box::pin(std::future::ready(true))
    }
}

/// Text the owner wrote, received over an authenticated channel. Only this crate builds one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerText(String);

impl OwnerText {
    /// Only after the channel authenticated the owner: the web host's Owner class (paired
    /// cookie, CSRF header, allowed Origin), or the owner's own message in the configured
    /// private Telegram chat ([`crate::telegram`]).
    pub(crate) fn authenticated(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// One persona's answer to the owner.
#[derive(Debug, Clone, PartialEq)]
pub struct PersonaReply {
    /// The persona's conversation, to continue next time.
    pub session_id: SessionId,
    pub outcome: String,
    pub text: String,
    /// Set when the turn stopped on a permission request: the session waits for the owner.
    pub permission: Option<PermissionAsk>,
    /// The tools the turn started calling; see [`crate::host::TurnEnd::tools_started`].
    pub tools_started: Vec<String>,
    /// The answers it drew; see [`crate::host::TurnEnd::drawn`].
    pub drawn: Vec<assistant_api::display::Answer>,
}

/// The definitions in effect: what the persona services' gates read at each action and what
/// the next session of each persona is composed from. A saved edit replaces it
/// ([`crate::persona_editor`]); a revoked grant thus reaches every session's next action, while
/// a widened one reaches only sessions built after the edit, the others keeping their ceiling.
#[derive(Debug)]
pub struct LiveRoster(
    std::sync::RwLock<Arc<Roster>>,
    /// Where the outside agents are declared, read at each action.
    Option<std::path::PathBuf>,
);

impl LiveRoster {
    pub fn new(roster: Arc<Roster>) -> Self {
        Self(std::sync::RwLock::new(roster), None)
    }

    /// [`Self::new`] offering `agent_delegate` only while one of the persona's agents is
    /// declared and enabled in `config_dir`.
    pub(crate) fn reading_agents(roster: Arc<Roster>, config_dir: std::path::PathBuf) -> Self {
        Self(std::sync::RwLock::new(roster), Some(config_dir))
    }

    /// The definitions in effect now.
    pub fn current(&self) -> Arc<Roster> {
        Arc::clone(&self.0.read().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn set(&self, roster: Arc<Roster>) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = roster;
    }
}

impl PersonaGrants for LiveRoster {
    fn granted(&self, persona: &Persona) -> Result<std::collections::BTreeSet<String>, String> {
        let roster = self.current();
        let mut granted = roster.granted(persona);
        if let (Some(config), Some(definition)) = (&self.1, roster.definition(persona))
            && granted.contains(crate::agent_work::AGENT_DELEGATE)
            && !crate::acp_agents::Agents::read(config).is_ok_and(|(_, declared)| {
                declared
                    .agents
                    .iter()
                    .any(|agent| agent.enabled && definition.agents.contains(&agent.id))
            })
        {
            granted.remove(crate::agent_work::AGENT_DELEGATE);
        }
        Ok(granted)
    }

    fn whole_servers(
        &self,
        persona: &Persona,
    ) -> Result<std::collections::BTreeSet<String>, String> {
        Ok(self.current().whole_servers(persona))
    }
}

/// No grants of the caller's: the gates read the definitions in effect ([`LiveRoster`]).
pub(crate) const LIVE: Option<GrantsOf> = None;

/// Makes a persona service's grants of the roster it starts with.
type GrantsOf = fn(Arc<Roster>) -> Arc<dyn PersonaGrants>;

/// How a call outside any conversation may be approved
/// ([`PersonaHost::call_mcp_with_rules`]).
#[derive(Clone, Copy)]
pub(crate) enum Sent {
    /// By a written `allow` rule alone.
    ByRule,
    /// As a granted read-only tool.
    Read,
    /// The same, with a file of the owner's among the arguments.
    File,
}

/// An MCP tool as a persona is granted it: its server, its name on that server and its wire
/// name (`mcp__<server>__<tool>`). All three must name the same admitted tool.
#[derive(Debug, Clone, Copy)]
pub struct GrantedMcpTool<'a> {
    pub server: &'a str,
    pub tool: &'a str,
    pub wire: &'a str,
}

/// The bounds of a persona's one-shot turn ([`PersonaHost::one_shot`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OneShotLimits {
    pub max_output_tokens: u64,
    pub max_answer_bytes: usize,
    /// For the whole turn, its preparation included.
    pub deadline: Duration,
}

/// A persona's folder as it is now: read by its session hooks when a session is built.
pub(crate) type LiveRoot = Arc<std::sync::RwLock<PathBuf>>;

/// The folder a [`LiveRoot`] holds now.
pub(crate) fn folder_of(root: &LiveRoot) -> PathBuf {
    root.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// A persona being served.
#[derive(Clone)]
pub(crate) struct Running {
    pub(crate) service: Service,
    root: LiveRoot,
    /// Where its file tools may act.
    pub(crate) files: Arc<Confinement>,
}

/// A change that could not be put in service for a persona.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub(crate) struct NotInService {
    pub persona: String,
    /// The MCP server, or `None` when the whole declaration file cannot be used.
    pub server: Option<String>,
    pub why: String,
    /// The former connection stays in service.
    pub kept_former: bool,
}

/// The four conversational personas, each with its own running session service.
pub struct PersonaHost {
    core: Arc<HostCore>,
}

/// What the host and its definition editor share.
pub(crate) struct HostCore {
    pub(crate) dirs: AssistantDirs,
    /// The engine the host serves, which the editor wakes when automatic tasks are switched on
    /// or off.
    pub(crate) engine: Engine,
    /// The definitions in effect for new sessions and for every grant check.
    pub(crate) live: Arc<LiveRoster>,
    /// The personas served now, each with its service, folder and confinement. A leaf lock:
    /// nothing is awaited and no other lock of this host is taken under it.
    running: std::sync::RwLock<BTreeMap<Persona, Running>>,
    /// Whether a persona created from now on is served: not by a host started for some alone.
    pub(crate) serves_new: bool,
    presence: Presence,
    /// Filled once the host exists: the Coordinator's introspection tools read it through a
    /// weak reference, so its services (which hold the hooks) never keep the host alive.
    introspected: crate::introspection::HostCell,
    pub(crate) model: Option<String>,
    /// Where every persona service's gate reads the persona's grants.
    pub(crate) grants: Arc<dyn PersonaGrants>,
    /// WithNav's folders and the `.git` search bound the roots were checked against.
    pub(crate) withnav: Vec<PathBuf>,
    pub(crate) boundary: Option<PathBuf>,
    /// Held across an edit's check, write and installation, so two edits never interleave.
    pub(crate) edits: Arc<tokio::sync::Mutex<()>>,
    /// How many times each persona's tools were asked to change: a preparation another one has
    /// overtaken is given up.
    wanted: std::sync::Mutex<std::collections::HashMap<Persona, u64>>,
    /// What the declared MCP servers offer, for the owner's editor; started at its first read.
    pub(crate) catalog: tokio::sync::Mutex<Option<crate::persona_editor::Catalog>>,
    /// WithNav's memory register (`data/withnav.db`), where the owner's facts for each persona
    /// are kept; `None` when it could not be opened.
    pub(crate) memory: Option<Arc<withnav_harness::memory::MemoryStore>>,
    /// What each persona's next sessions read when its memory is on, its own entries and the
    /// shared ones. Refreshed by every change made through [`crate::persona_memory`].
    pub(crate) facts: std::sync::RwLock<BTreeMap<Persona, Vec<String>>>,
    /// The extensions the Coordinator writes and the owner approves.
    pub(crate) extensions: Arc<crate::extensions::Extensions>,
    /// Whether any persona's next sessions read them: the owner's switch for all, over each
    /// persona's own.
    pub(crate) memory_read: std::sync::atomic::AtomicBool,
    /// The one lock over all that is written of the owner: an entry, its erasing, a lesson that waits
    /// or is published, the switch of the learning, the note of a conversation's deletion and the
    /// erasing of its words. What a writer checked under it still holds when it writes.
    ///
    /// Order: after [`Self::deletions`], and the last one taken, SQLite's own locks aside. Nothing is awaited under it that may
    /// itself wait for it: neither a model, nor `Service::delete`, which stops a turn that may be
    /// waiting here to remember something.
    pub(crate) memory_writes: tokio::sync::Mutex<()>,
    /// Where a test stops the owner's deletion once it failed, before its note is cleared: nothing
    /// seen from outside happens there.
    /// Holds a replacement between reading who holds a server and writing it, for a test.
    #[cfg(test)]
    pub(crate) replacing: std::sync::OnceLock<Arc<tokio::sync::Barrier>>,
    #[cfg(test)]
    pub(crate) failed_deletion: std::sync::OnceLock<Arc<tokio::sync::Barrier>>,
    /// Serializes the attempts to delete a conversation, all conversations together: the owner's,
    /// from its note to its end, and a look's finishing of one still noted once it holds this. A
    /// look that had listed the notes while an attempt was under way deleted the conversation after
    /// that attempt failed and the owner was told it was still there (found by reading on
    /// 2026-12-23).
    ///
    /// Order: before [`Self::memory_writes`], never under it. `Service::delete` is awaited under it,
    /// and the turn it stops never takes it.
    pub(crate) deletions: tokio::sync::Mutex<()>,
    /// Counts the times the learning was switched off; a reading under way ends at the next.
    pub(crate) learning_stops: tokio::sync::watch::Sender<u64>,
    /// The works entrusted to outside agents running here.
    pub(crate) agent_runs: crate::agent_work::AgentRuns,
    /// The kept displays being read again now.
    pub(crate) refreshing: crate::displays::refresh::Running,
}

impl PersonaHost {
    /// Starts one service per persona over `<data>/personas/<persona>.db`. `model` overrides
    /// every persona's model; without it a persona uses the model `config.json` assigns to its
    /// agent, then the `model` its definition names, then the default agent's (`assistant`). The Coordinator's engine tools work on
    /// `engine`.
    /// `presence` says whether the owner takes part in the sessions: the web host serving the
    /// owner's conversations passes [`Presence::Owner`]; a host running sessions nobody attends
    /// passes [`Presence::Unattended`], whose file tools act inside each root only and whose
    /// Coordinator gets no engine write.
    pub fn start(
        dirs: &AssistantDirs,
        model: Option<String>,
        engine: &Engine,
        presence: Presence,
    ) -> Result<Self, HostError> {
        Self::start_below(dirs, model, None, engine, LIVE, None, presence)
    }

    /// [`PersonaHost::start`] for `personas` alone: the others get no service, so nothing of
    /// their composition, conversation database or MCP servers is opened. Every definition, root
    /// and skill folder is checked whichever personas start.
    pub fn start_only(
        dirs: &AssistantDirs,
        model: Option<String>,
        personas: &[Persona],
        engine: &Engine,
        presence: Presence,
    ) -> Result<Self, HostError> {
        Self::start_below(dirs, model, Some(personas), engine, LIVE, None, presence)
    }

    /// [`PersonaHost::start_only`] with the persona grants read at each action from what
    /// `grants` makes of the roster, instead of the roster itself.
    pub fn start_with(
        dirs: &AssistantDirs,
        model: Option<String>,
        personas: &[Persona],
        engine: &Engine,
        presence: Presence,
        grants: impl FnOnce(Arc<Roster>) -> Arc<dyn PersonaGrants>,
    ) -> Result<Self, HostError> {
        Self::start_below(
            dirs,
            model,
            Some(personas),
            engine,
            Some(grants),
            None,
            presence,
        )
    }

    /// [`PersonaHost::start_with`] with the roots' `.git` search bounded to `boundary`, see
    /// [`Roster::roots_below`]. Without `grants`, the gates read the definitions in effect
    /// ([`LiveRoster`]).
    pub(crate) fn start_below(
        dirs: &AssistantDirs,
        model: Option<String>,
        personas: Option<&[Persona]>,
        engine: &Engine,
        grants: Option<impl FnOnce(Arc<Roster>) -> Arc<dyn PersonaGrants>>,
        boundary: Option<&std::path::Path>,
        presence: Presence,
    ) -> Result<Self, HostError> {
        dirs.create()?;
        // A server's save cut in the middle is taken back before anything reads what it wrote.
        if let Err(error) = crate::mcp_journal::undo(&dirs.config_dir) {
            tracing::warn!(%error, "an interrupted MCP save could not be taken back yet");
        }
        let roster = Arc::new(Roster::load(&dirs.personas_dir)?);
        // Recorded before anything can change a definition, so that a tool removed later is
        // never taken for a new one.
        let built_in: Vec<Persona> = roster.personas().cloned().collect();
        if let Err(error) =
            crate::persona_update::updates(&dirs.config_dir, &dirs.personas_dir, &built_in)
        {
            tracing::warn!(%error, "what updates bring to the personas is not recorded");
        }
        let live = Arc::new(LiveRoster::reading_agents(
            Arc::clone(&roster),
            dirs.config_dir.clone(),
        ));
        let withnav = crate::dirs::withnav_dirs();
        let roots = roster.roots_below(dirs, &withnav, boundary)?;
        let serves_new = personas.is_none();
        let grants = match grants {
            Some(grants) => grants(Arc::clone(&roster)),
            None => Arc::clone(&live) as Arc<dyn PersonaGrants>,
        };
        // A proposed workflow links to one of the host's conversational personas, whichever of
        // them get a service in this process.
        engine.set_personas(roster.personas().map(Persona::id));
        // Every persona of the roster, built-in or added by the owner, unless the caller chose.
        let all: Vec<Persona> = roster.personas().cloned().collect();
        let personas = personas.unwrap_or(&all);
        crate::dirs::create_private(&dirs.data_dir.join("personas"))?;
        install_skills(dirs, &roster, &roots)?;
        allow_own_tools(dirs)?;
        // A home that cannot keep the rule still starts: each drawing then asks the owner.
        if let Err(error) = crate::displays::tool::allow(&dirs.data_dir) {
            tracing::warn!(%error, "drawing an answer will ask for permission");
        }
        let memory = match withnav_harness::memory::MemoryStore::open(&dirs.data_dir) {
            Ok(store) => Some(Arc::new(store)),
            Err(error) => {
                tracing::warn!(%error, "the personas' memory is unavailable");
                None
            }
        };
        let facts = roster
            .personas()
            .map(|persona| {
                let facts = memory
                    .as_deref()
                    .map(|store| crate::persona_memory::active_facts(store, persona))
                    .unwrap_or_default();
                (persona.clone(), facts)
            })
            .collect();
        let (memory_settings, _) =
            crate::settings::read_memory(&dirs.config_dir).map_err(|reason| {
                crate::dirs::DirsError::Settings {
                    path: dirs.config_dir.join(crate::dirs::SETTINGS_FILE),
                    reason,
                }
            })?;
        let core = Arc::new(HostCore {
            dirs: dirs.clone(),
            engine: engine.clone(),
            live,
            running: Default::default(),
            serves_new,
            presence,
            introspected: Default::default(),
            model,
            grants,
            withnav,
            boundary: boundary.map(std::path::Path::to_path_buf),
            edits: Default::default(),
            wanted: Default::default(),
            catalog: tokio::sync::Mutex::new(None),
            memory,
            facts: std::sync::RwLock::new(facts),
            extensions: Arc::new(crate::extensions::Extensions::new(
                dirs,
                engine.clone(),
                crate::n1::HostTransform::next_to_exe().worker(),
            )),
            memory_read: memory_settings.read.into(),
            memory_writes: Default::default(),
            deletions: Default::default(),
            #[cfg(test)]
            replacing: Default::default(),
            #[cfg(test)]
            failed_deletion: Default::default(),
            learning_stops: tokio::sync::watch::Sender::new(0),
            refreshing: Default::default(),
            agent_runs: Default::default(),
        });
        for persona in personas {
            let Some(root) = roots.get(persona) else {
                return Err(crate::personas::DefinitionError {
                    file: crate::personas::definition_file(&dirs.personas_dir, persona),
                    field: None,
                    reason: format!(
                        "{} has no definition: it is not a conversational persona",
                        persona.id()
                    ),
                }
                .into());
            };
            core.start_persona(&roster, persona, root)?;
        }
        core.extensions.attach(&core);
        engine.set_extensions(Arc::new(crate::extensions::Port(Arc::downgrade(
            &core.extensions,
        ))));
        let _ = core.introspected.set(Arc::downgrade(&core));
        // The engine's tool and agent steps run through these services from now on; the ports
        // hold the host weakly, so the engine never keeps it alive.
        engine.set_tools(crate::persona_tools::HostTools::new(&core));
        engine.set_agents(crate::persona_agents::HostAgents::new(&core));
        engine.set_models(crate::decision_models::HostModels::new(
            dirs.config_dir.clone(),
        ));
        // The N1 worker sits next to the `bosco` executable; `available` refuses a transform
        // workflow until it is there. No in-process fallback is ever installed.
        engine.set_transform_runner(std::sync::Arc::new(crate::n1::HostTransform::next_to_exe()));
        // No session runs yet: each service starts with its persona's remembered facts.
        let live = core.live.current();
        for (persona, service) in core.services() {
            service.replace_composition(core.composition(&live, &persona));
        }
        Ok(Self { core })
    }

    /// What the host and its channels share.
    pub(crate) fn core(&self) -> &Arc<HostCore> {
        &self.core
    }

    /// The host over `core`, for a channel that holds it weakly between its turns.
    pub(crate) fn from_core(core: Arc<HostCore>) -> Self {
        Self { core }
    }

    /// Shortens how long an agent's permission question waits, for a test.
    pub fn set_agent_ask_limit(&self, limit: std::time::Duration) {
        self.core.agent_runs.asks.set_limit(limit);
    }

    /// Shortens the deadline and lock of the outside agents' works, for a test that cannot
    /// wait them out.
    #[doc(hidden)]
    pub fn set_agent_limits(&self, deadline: std::time::Duration, lease: std::time::Duration) {
        self.core.agent_runs.set_limits(deadline, lease);
    }

    /// Ends the outside agents' processes and records their tasks' end, as a stopping host does.
    pub async fn stop_agent_works(&self) {
        self.core.agent_runs.stop_all().await;
    }

    pub fn service(&self, persona: impl std::borrow::Borrow<Persona>) -> Option<Service> {
        self.core.service(persona.borrow())
    }

    /// The definitions in effect: the host's start, then every edit saved since.
    pub fn roster(&self) -> Arc<Roster> {
        self.core.live.current()
    }

    /// Where the definitions in effect are read.
    pub fn live_roster(&self) -> Arc<LiveRoster> {
        Arc::clone(&self.core.live)
    }

    /// The owner's remembered facts of this host's personas.
    pub fn memory(&self) -> crate::persona_memory::PersonaMemory {
        crate::persona_memory::PersonaMemory::new(Arc::clone(&self.core))
    }

    /// Fires the owner's scheduled missions as they come due on `engine`, until the host is
    /// dropped: the loop `bosco serve` runs ([`crate::missions`]).
    pub fn run_missions(
        &self,
        engine: Engine,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        crate::missions::run_missions(Arc::downgrade(&self.core), engine)
    }

    /// Claims the missions due now on `engine` and starts their turns; returns the turns.
    pub async fn fire_due_missions(&self, engine: &Engine) -> Vec<tokio::task::JoinHandle<()>> {
        crate::missions::fire_due(&self.core, engine).await
    }

    /// Reads the owner's conversations that have come to rest, once.
    pub async fn look_for_lessons(&self) {
        crate::learning::look(&self.core).await;
    }

    /// Learns from the owner's conversations as they come to rest, until the host is dropped: the
    /// loop `bosco serve` runs ([`crate::learning`]).
    pub fn run_learning(&self) -> impl std::future::Future<Output = ()> + Send + 'static {
        crate::learning::run(Arc::downgrade(&self.core))
    }

    /// The editor of this host's persona definitions.
    pub fn editor(&self) -> crate::persona_editor::PersonaEditor {
        crate::persona_editor::PersonaEditor::new(Arc::clone(&self.core))
    }

    /// The composition `persona`'s next session runs with.
    pub fn composition(&self, persona: impl std::borrow::Borrow<Persona>) -> Arc<HostComposition> {
        let persona = persona.borrow();
        self.core.composition(&self.core.live.current(), persona)
    }

    /// Continues `persona`'s conversation `session` (a new one when `None`, or when it is no
    /// longer stored), sends `text` as the owner's and waits for the turn to end.
    pub async fn converse(
        &self,
        persona: impl std::borrow::Borrow<Persona>,
        session: Option<SessionId>,
        text: &OwnerText,
        timeout: Duration,
    ) -> Result<PersonaReply, HostError> {
        let persona = persona.borrow();
        let id = self.open_conversation(persona, session).await?;
        let content = vec![ContentBlock::Text {
            text: text.as_str().to_owned(),
        }];
        self.say_in(&self.service_of(persona)?, id, content, timeout, || {})
            .await
    }

    /// The conversation `session` of `persona`, continued, or a new one.
    pub(crate) async fn open_conversation(
        &self,
        persona: &Persona,
        session: Option<SessionId>,
    ) -> Result<SessionId, HostError> {
        let service = self.service_of(persona)?;
        let model = self.core.model.clone();
        let workspace = &self.workspace(persona);
        let service = &service;
        let agent = Some(persona.id());
        // A conversation is continued only in the folder it worked in: one stored under another
        // root (the persona's root was moved since) is refused before anything is resumed.
        if let Some(id) = session {
            check_continuation(id, service.session_summary(id).await, workspace)?;
        }
        let id = match session {
            Some(id) => match service
                .create_or_resume_session_as(workspace, model.as_deref(), false, agent, Some(id))
                .await
            {
                Ok((id, _)) => id,
                Err(ServerError::SessionNotFound(_)) => service
                    .create_session_as(workspace, model.as_deref(), false, agent)
                    .await
                    .map_err(|e| HostError::NotStarted(Box::new(e.into())))?,
                Err(error) => return Err(HostError::NotStarted(Box::new(error.into()))),
            },
            None => service
                .create_session_as(workspace, model.as_deref(), false, agent)
                .await
                .map_err(|e| HostError::NotStarted(Box::new(e.into())))?,
        };
        Ok(id)
    }

    /// Sends the owner's `content` to conversation `id` and waits for the turn to end;
    /// `submitted` runs once the conversation has accepted it.
    pub(crate) async fn say_in(
        &self,
        service: &Service,
        id: SessionId,
        content: Vec<ContentBlock>,
        timeout: Duration,
        submitted: impl FnOnce() + Send,
    ) -> Result<PersonaReply, HostError> {
        let end =
            send_content_and_wait(service, id, OWNER_SOURCE, content, timeout, submitted).await?;
        Ok(PersonaReply {
            session_id: id,
            outcome: end.outcome,
            text: end.text,
            permission: end.permission,
            tools_started: end.tools_started,
            drawn: end.drawn,
        })
    }

    /// Gives the owner's answer to the permission request `ask` that `persona`'s session
    /// `session` stopped on, and waits for the resumed turn. `allow` runs that one call once;
    /// otherwise the call is refused and the model reads the refusal. A session that was
    /// stopped since (a restart) or that waits on another request refuses the answer as stale.
    pub async fn answer_permission(
        &self,
        persona: impl std::borrow::Borrow<Persona>,
        session: SessionId,
        ask: &PermissionAsk,
        allow: bool,
        timeout: Duration,
    ) -> Result<PersonaReply, HostError> {
        use withnav_harness::agent::permissions::PermissionDecision;
        let decision = if allow {
            PermissionDecision::AllowOnce
        } else {
            PermissionDecision::Reject {
                message: Some("The owner declined this.".into()),
            }
        };
        let unheard = tokio::sync::oneshot::channel().0;
        self.decide(persona.borrow(), session, ask, decision, timeout, unheard)
            .await
    }

    /// [`Self::answer_permission`] with any decision; `resolved` is told once it has taken
    /// effect, with whether an Always rule was saved.
    pub(crate) async fn decide(
        &self,
        persona: &Persona,
        session: SessionId,
        ask: &PermissionAsk,
        decision: withnav_harness::agent::permissions::PermissionDecision,
        timeout: Duration,
        resolved: tokio::sync::oneshot::Sender<bool>,
    ) -> Result<PersonaReply, HostError> {
        let service = self.service_of(persona)?;
        let end = answer_and_wait(&service, session, ask, decision, timeout, resolved).await?;
        Ok(PersonaReply {
            session_id: session,
            outcome: end.outcome,
            text: end.text,
            permission: end.permission,
            tools_started: end.tools_started,
            drawn: end.drawn,
        })
    }

    /// Calls `tool`, granted to `persona`, once with `arguments`, outside any conversation, for
    /// `requester` (a workflow run): through
    /// `persona`'s own service, its admitted servers, its current tool ceiling and live grants,
    /// and the permission rules of its root and agent, approved only by a written `allow` rule
    /// ([`Service::call_mcp_unattended`]). `Err` means nothing was sent; a persona this host
    /// does not serve has no tool to call.
    pub async fn call_mcp_tool(
        &self,
        persona: &Persona,
        requester: &str,
        tool: GrantedMcpTool<'_>,
        arguments: serde_json::Map<String, serde_json::Value>,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<withnav_harness::mcp::DirectOutcome, withnav_harness::session::UnattendedRefusal>
    {
        self.call_mcp_with_rules(persona, requester, tool, arguments, cancel, Sent::ByRule)
            .await
    }

    pub(crate) async fn call_mcp_with_rules(
        &self,
        persona: &Persona,
        requester: &str,
        tool: GrantedMcpTool<'_>,
        arguments: serde_json::Map<String, serde_json::Value>,
        cancel: &tokio_util::sync::CancellationToken,
        sent: Sent,
    ) -> Result<withnav_harness::mcp::DirectOutcome, withnav_harness::session::UnattendedRefusal>
    {
        use withnav_harness::session::{UnattendedCall, UnattendedRefusal};
        let (Some(service), Some(root)) = (self.service(persona), self.core.root(persona)) else {
            return Err(UnattendedRefusal::NotAdmitted);
        };
        // The service's gate reads grants by wire name, which two (server, tool) pairs can
        // share; the pair itself must be granted now, by the definitions in effect.
        let exact = self
            .core
            .live
            .current()
            .definition(persona)
            .is_some_and(|definition| definition.grants_mcp(tool.server, tool.tool));
        if !exact {
            return Err(UnattendedRefusal::Gated(format!(
                "{} is not granted {}/{} now",
                persona.id(),
                tool.server,
                tool.tool
            )));
        }
        let call = UnattendedCall {
            workspace: &root,
            agent: persona.id(),
            requester,
            server: tool.server,
            tool: tool.tool,
            wire: tool.wire,
            arguments,
        };
        match sent {
            Sent::ByRule => service.call_mcp_unattended(call, cancel).await,
            Sent::Read => service.call_mcp_granted_read(call, cancel).await,
            Sent::File => service.call_mcp_granted_file(call, cancel).await,
        }
    }

    /// One turn of `persona` outside any conversation: its own service, agent, model and
    /// contract, the approved `goal`, and `data` (values the caller projected) sent as data,
    /// not as the owner's words. The turn holds no tool, reads no remembered fact, history,
    /// local instructions or skill, is never stored, and returns only a finished answer within
    /// `limits` ([`Service::one_shot_turn`]). A persona this host does not serve is
    /// [`OneShotError::Unprepared`].
    pub async fn one_shot(
        &self,
        persona: &Persona,
        goal: &str,
        data: &str,
        limits: OneShotLimits,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<String, OneShotError> {
        let (Some(service), Some(root)) = (self.service(persona), self.core.root(persona)) else {
            return Err(OneShotError::Unprepared);
        };
        // The persona's own composition, without the remembered facts its conversations read.
        let host = service_composition(
            &self.core.live.current(),
            persona,
            Arc::clone(&self.core.grants),
            self.core.files(persona),
        );
        let turn = OneShotTurn {
            workspace: &root,
            agent: persona.id(),
            model: self.core.model.as_deref(),
            host,
            goal,
            data,
            max_output_tokens: limits.max_output_tokens,
            max_answer_bytes: limits.max_answer_bytes,
            deadline: limits.deadline,
        };
        service.one_shot_turn(turn, cancel).await
    }

    /// One turn of `persona` outside any conversation, in which it holds `tools` alone, for at
    /// most `steps` requests: [`Self::one_shot`] for an answer the model gives by a tool.
    pub(crate) async fn answer_with(
        &self,
        persona: &Persona,
        goal: &str,
        data: &str,
        (tools, steps): (Vec<Box<dyn withnav_harness::tools::Tool>>, usize),
        limits: OneShotLimits,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<String, OneShotError> {
        let (Some(service), Some(root), Some(files)) = (
            self.service(persona),
            self.core.root(persona),
            self.core.files(persona),
        ) else {
            return Err(OneShotError::Unprepared);
        };
        let roster = self.core.live.current();
        let mut host = service_composition(&roster, persona, Arc::clone(&self.core.grants), None);
        Arc::make_mut(&mut host).gate = Some(Arc::new(crate::grants::WorkflowGate(files)));
        let turn = BoundedTurn {
            turn: OneShotTurn {
                workspace: &root,
                agent: persona.id(),
                model: self.core.model.as_deref(),
                host,
                goal,
                data,
                max_output_tokens: limits.max_output_tokens,
                max_answer_bytes: limits.max_answer_bytes,
                deadline: limits.deadline,
            },
            native_tools: &[],
            host_tools: tools,
            max_turns: steps,
            observer: &Unrecorded,
        };
        service.bounded_turn(turn, cancel).await
    }

    fn service_of(&self, persona: &Persona) -> Result<Service, HostError> {
        self.service(persona)
            .ok_or_else(|| HostError::NotStarted(Box::new(HostError::StreamEnded)))
    }

    /// Runs an approved workflow step without starting a persona conversation.
    pub async fn bounded_turn(
        &self,
        request: BoundedAgentRequest,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<String, OneShotError> {
        let roster = self.core.live.current();
        let persona = roster
            .persona(&request.turn.persona)
            .ok_or(OneShotError::Unprepared)?;
        let service = self.service(persona).ok_or(OneShotError::Unprepared)?;
        let root = self.core.root(persona).ok_or(OneShotError::Unprepared)?;
        let files = self.core.files(persona).ok_or(OneShotError::Unprepared)?;
        let mut host = service_composition(&roster, persona, Arc::clone(&self.core.grants), None);
        Arc::make_mut(&mut host).gate = Some(Arc::new(crate::grants::WorkflowGate(files)));
        let unknown = Arc::new(AtomicBool::new(false));
        let run = async {
            let mut tools = crate::workflow_tools::bounded_tools(
                &self.core.engine,
                persona,
                format!("{}:{}", request.run_id, request.step_id),
                &request.tools,
                request.observer.clone(),
            )
            .await
            .map_err(|_| OneShotError::Unprepared)?;
            for (server, name) in request
                .tools
                .iter()
                .filter_map(|tool| tool.strip_prefix(AGENT_MCP_TOOL_PREFIX)?.split_once('/'))
            {
                tools.push(
                    crate::persona_tools::agent_step_mcp(
                        &self.core,
                        persona,
                        &request.run_id,
                        server,
                        name,
                        &unknown,
                    )
                    .await,
                );
            }
            if request.tools.iter().any(|tool| tool == "fetch") {
                // Takes the place of the harness's own, which trusts a decision nobody made here.
                tools.push(crate::persona_tools::agent_step_fetch(
                    &self.core,
                    persona,
                    &request.run_id,
                ));
            }
            if request.tools.iter().any(|tool| tool == "bash") {
                // Takes the place of the harness's own, which hands a command this whole
                // process's environment.
                tools.push(persona_bash());
            }
            let observer = WorkflowObserver(request.observer.as_ref(), &unknown);
            service
                .bounded_turn(
                    BoundedTurn {
                        turn: OneShotTurn {
                            workspace: &root,
                            agent: persona.id(),
                            model: self.core.model.as_deref(),
                            host,
                            goal: &request.turn.goal,
                            data: &request.turn.data,
                            max_output_tokens: request.turn.max_output_tokens,
                            max_answer_bytes: request.turn.max_answer_bytes,
                            deadline: request.turn.timeout,
                        },
                        native_tools: &request.tools,
                        host_tools: tools,
                        max_turns: request.max_turns,
                        observer: &observer,
                    },
                    cancel,
                )
                .await
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(OneShotError::Cancelled),
            result = tokio::time::timeout(request.turn.timeout, run) => result.unwrap_or(Err(OneShotError::TimedOut)),
        }
    }

    /// The folder `persona`'s sessions work in: its root. Mail extraction has none.
    ///
    /// # Panics
    /// For mail extraction, which is never a conversation partner.
    pub fn workspace(&self, persona: impl std::borrow::Borrow<Persona>) -> PathBuf {
        self.core
            .root(persona.borrow())
            .expect("every served persona has a root")
    }

    /// Stops every persona's sessions.
    pub async fn close(&self) {
        for (_, service) in self.core.services() {
            service.close_all().await;
        }
        if let Some(catalog) = self.core.catalog.lock().await.take() {
            catalog.close().await;
        }
    }
}

/// A persona's working folder, resolved.
pub(crate) struct OwnFolder {
    pub(crate) path: PathBuf,
    /// The owner pointed it, by the definition's `root` or a link, at a folder outside the one
    /// the assistant keeps its personas' folders in.
    pub(crate) outside: bool,
}

impl HostCore {
    fn running(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<Persona, Running>> {
        self.running.read().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn service(&self, persona: &Persona) -> Option<Service> {
        self.running().get(persona).map(|r| r.service.clone())
    }

    pub(crate) fn is_running(&self, persona: &Persona) -> bool {
        self.running().contains_key(persona)
    }

    pub(crate) fn services(&self) -> Vec<(Persona, Service)> {
        self.running()
            .iter()
            .map(|(persona, r)| (persona.clone(), r.service.clone()))
            .collect()
    }

    /// The folder `persona`'s sessions work in, while it is served.
    pub(crate) fn root(&self, persona: &Persona) -> Option<PathBuf> {
        self.running().get(persona).map(|r| folder_of(&r.root))
    }

    pub(crate) fn roots(&self) -> Vec<(Persona, PathBuf)> {
        self.running()
            .iter()
            .map(|(persona, r)| (persona.clone(), folder_of(&r.root)))
            .collect()
    }

    pub(crate) fn files(&self, persona: &Persona) -> Option<Arc<Confinement>> {
        self.running().get(persona).map(|r| Arc::clone(&r.files))
    }

    /// Starts `persona`'s service of `roster`, its sessions working in `root`, and serves it.
    fn start_persona(
        &self,
        roster: &Roster,
        persona: &Persona,
        root: &std::path::Path,
    ) -> Result<(), HostError> {
        let files = self.confinement(root)?;
        let live_root: LiveRoot =
            Arc::new(std::sync::RwLock::new(files.canonical_root().to_path_buf()));
        // Every persona's hook installs its engine tools (the Coordinator's six, the task
        // board's two for another); its grants, read live, decide what a session is offered,
        // and its access is read when each session starts.
        let engine_tools = {
            let live = Arc::clone(&self.live);
            let reading = persona.clone();
            Some(crate::engine_tools::EngineHooks::for_persona(
                self.engine.clone(),
                persona.clone(),
                Arc::clone(&live_root),
                Arc::new(move || {
                    live.current()
                        .definition(&reading)
                        .map_or(AgentAccess::ReadOnly, |definition| definition.agent.access)
                }),
                self.presence,
            ))
        };
        let hooks: Arc<dyn SessionHooks> = Arc::new(PersonaHooks {
            root: Arc::clone(&live_root),
            engine: engine_tools,
            introspection: (persona.is_coordinator()).then(|| Arc::clone(&self.introspected)),
            delegation: persona.is_coordinator().then(|| self.engine.clone()),
            persona: persona.clone(),
            memory: Arc::clone(&self.introspected),
            workflows: self.engine.clone(),
        });
        let config = SessionConfig {
            history_db: self
                .dirs
                .data_dir
                .join("personas")
                .join(format!("{}.db", persona.id())),
            ..persona_config(&self.dirs, persona)
        };
        let service = crate::persona_mcp::start_service(
            config,
            Some(PersonaService {
                roster,
                persona: persona.clone(),
                grants: Arc::clone(&self.grants),
                files: Arc::clone(&files),
            }),
            self.gated_cache(persona),
            hooks,
        )?;
        // engine.db's lock makes this process the only server of the personas' databases: what
        // a killed one left open is closed here, before any session starts.
        service
            .history()
            .keep_cut_replies()
            .map_err(ServerError::History)?;
        self.running
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                persona.clone(),
                Running {
                    service,
                    root: live_root,
                    files,
                },
            );
        Ok(())
    }

    fn confinement(&self, root: &std::path::Path) -> Result<Arc<Confinement>, HostError> {
        let protected = protected_from_personas(&self.dirs, &self.withnav);
        Ok(Arc::new(
            Confinement::new(root, &protected, self.presence).map_err(|source| {
                crate::dirs::DirsError::Create {
                    path: root.to_path_buf(),
                    source,
                }
            })?,
        ))
    }

    /// Serves `persona`, which `roster` adds, from now on. Its definition file is written.
    /// On failure nothing changes.
    pub(crate) fn add_persona(
        &self,
        roster: Arc<Roster>,
        persona: &Persona,
    ) -> Result<(), HostError> {
        if self.serves_new {
            let roots = roster.roots_below(&self.dirs, &self.withnav, self.boundary.as_deref())?;
            let own: BTreeMap<Persona, PathBuf> = roots
                .into_iter()
                .filter(|(other, _)| other == persona)
                .collect();
            install_skills(&self.dirs, &roster, &own)?;
            if let Some(root) = own.get(persona) {
                self.start_persona(&roster, persona, root)?;
            }
        }
        let facts = self
            .memory
            .as_deref()
            .map(|store| crate::persona_memory::active_facts(store, persona))
            .unwrap_or_default();
        self.facts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(persona.clone(), facts);
        self.live.set(Arc::clone(&roster));
        self.engine.set_personas(roster.personas().map(Persona::id));
        if let Some(service) = self.service(persona) {
            service.replace_composition(self.composition(&roster, persona));
        }
        self.engine.notify_board_changed();
        Ok(())
    }

    /// Stops serving `persona`: its sessions are closed and its databases let go.
    pub(crate) async fn retire(&self, persona: &Persona) {
        let running = self
            .running
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(persona);
        if let Some(running) = running {
            running.service.close_all().await;
        }
        self.facts
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(persona);
    }

    /// Makes `persona` work in the folder `roster` gives it, when that moved: its
    /// conversations follow, from their next message.
    pub(crate) async fn move_root(
        &self,
        roster: &Roster,
        persona: &Persona,
    ) -> Result<(), HostError> {
        let (Some(service), Some(from)) = (self.service(persona), self.root(persona)) else {
            return Ok(());
        };
        let roots = roster.roots_below(&self.dirs, &self.withnav, self.boundary.as_deref())?;
        let Some(root) = roots.get(persona) else {
            return Ok(());
        };
        let mut files = self.confinement(root)?;
        let to = files.canonical_root().to_path_buf();
        if to == from {
            return Ok(());
        }
        if let (Some(former), Some(files)) = (self.files(persona), Arc::get_mut(&mut files)) {
            files.keep_sessions_of(&former);
        }
        service.move_workspace(&from, &to).await?;
        let mut running = self.running.write().unwrap_or_else(|e| e.into_inner());
        if let Some(running) = running.get_mut(persona) {
            *running.root.write().unwrap_or_else(|e| e.into_inner()) = to;
            running.files = files;
        }
        Ok(())
    }

    /// Puts the definitions in effect and the declared MCP servers into the services of
    /// `personas`: what a conversation takes up at its next message. Returns what could not be;
    /// the former connection stays for it.
    ///
    /// `saved` is [`Self::edits`], held since the change was written: the change is counted
    /// before anyone else can write, then servers are connected with no lock held, so a silent
    /// one holds back no other edit.
    pub(crate) async fn put_in_service(
        &self,
        saved: tokio::sync::MutexGuard<'_, ()>,
        personas: &[Persona],
    ) -> Vec<NotInService> {
        let asked: Vec<(Persona, u64)> = {
            let mut wanted = self.wanted.lock().unwrap_or_else(|e| e.into_inner());
            personas
                .iter()
                .map(|persona| {
                    let count = wanted.entry(persona.clone()).or_default();
                    *count += 1;
                    (persona.clone(), *count)
                })
                .collect()
        };
        drop(saved);
        let applied = asked
            .iter()
            .map(|(persona, asked)| self.put_one_in_service(persona, *asked));
        futures_util::future::join_all(applied)
            .await
            .into_iter()
            .flatten()
            .collect()
    }

    async fn put_one_in_service(&self, persona: &Persona, asked: u64) -> Vec<NotInService> {
        let report = |server: Option<String>, why: String, kept_former| NotInService {
            persona: persona.id().to_owned(),
            server,
            why,
            kept_former,
        };
        // A later change takes this one with it, and answers for both.
        let superseded = || {
            let wanted = self.wanted.lock().unwrap_or_else(|e| e.into_inner());
            wanted.get(persona) != Some(&asked)
        };
        let (service, scope) = {
            let _edits = self.edits.lock().await;
            let roster = self.live.current();
            let (Some(service), Some(definition)) =
                (self.service(persona), roster.definition(persona))
            else {
                return Vec::new();
            };
            if superseded() {
                return Vec::new();
            }
            let scope = crate::persona_mcp::scope(
                &self.dirs.config_dir,
                &definition.mcp,
                &definition.mcp_servers,
            );
            (service, scope)
        };
        let staged = match scope {
            Ok(scope) => Ok(service.stage_tool_scope(scope).await),
            Err(error) => Err(error),
        };
        let _edits = self.edits.lock().await;
        if superseded() || self.service(persona).is_none() {
            if let Ok(staged) = staged {
                service.discard_tool_scope(staged);
            }
            return Vec::new();
        }
        let roster = self.live.current();
        let composition = self.composition(&roster, persona);
        match staged {
            Ok(staged) => service
                .replace_composition_and_tools(composition, staged)
                .into_iter()
                .map(|r| report(Some(r.server_id), r.why, r.kept_former))
                .collect(),
            Err(error) => {
                service.replace_composition(composition);
                vec![report(None, error.to_string(), true)]
            }
        }
    }

    /// [`Self::put_in_service`] for every persona served.
    pub(crate) async fn put_all_in_service(
        &self,
        saved: tokio::sync::MutexGuard<'_, ()>,
    ) -> Vec<NotInService> {
        let personas: Vec<Persona> = self.running().keys().cloned().collect();
        self.put_in_service(saved, &personas).await
    }

    /// Whether `persona` may read files now, by the grants its gate reads; not when they cannot
    /// be read.
    pub(crate) fn reads_files(&self, persona: &Persona) -> bool {
        self.grants
            .granted(persona)
            .is_ok_and(|granted| granted.contains("read"))
    }

    /// The folder `persona`'s sessions work in.
    pub(crate) fn own_folder(&self, persona: &Persona) -> Option<OwnFolder> {
        let path = self.files(persona)?.canonical_root().to_path_buf();
        // Compared resolved, so a link in place of a default folder counts as outside.
        let outside = std::fs::canonicalize(&self.dirs.persona_roots)
            .map_or(true, |ours| path == ours || !path.starts_with(ours));
        Some(OwnFolder { path, outside })
    }

    /// Whether `persona` is served in `roster`: its definition is in effect there and its
    /// service runs.
    pub(crate) fn serves_in(&self, roster: &Roster, persona: &str) -> bool {
        roster
            .persona(persona)
            .is_some_and(|persona| self.is_running(persona))
    }

    /// Whether `persona` is served now: its definition is in effect and its service runs.
    pub(crate) fn serves(&self, persona: &str) -> bool {
        let live = self.live.current();
        self.serves_in(&live, persona)
    }

    /// The ids of the personas served in `roster` whose definition has automatic tasks on.
    pub(crate) fn auto_task_personas_in(&self, roster: &Roster) -> Vec<String> {
        self.running()
            .keys()
            .filter(|persona| {
                roster
                    .definition(*persona)
                    .is_some_and(|definition| definition.auto_tasks)
            })
            .map(|persona| persona.id().to_owned())
            .collect()
    }

    /// The ids of the personas served now whose live definition has automatic tasks on.
    #[cfg(test)]
    pub(crate) fn auto_task_personas(&self) -> Vec<String> {
        let live = self.live.current();
        self.auto_task_personas_in(&live)
    }

    /// The automatic-task bounds from the shared settings and the per-persona limits in
    /// `roster`: a persona without an override inherits the shared defaults.
    pub(crate) fn auto_task_limits(&self, roster: &Roster) -> AutoTaskLimits {
        // Read now: the owner's save is in effect at the next look at the board. A file that
        // cannot be read keeps what the start read.
        let settings = self
            .dirs
            .clone()
            .configured()
            .map_or(self.dirs.auto_tasks, |dirs| dirs.auto_tasks);
        let personas = roster
            .personas()
            .filter_map(|persona| {
                let definition = roster.definition(persona)?;
                (definition.auto_tasks_concurrent.is_some()
                    || definition.auto_tasks_per_hour.is_some())
                .then(|| {
                    (
                        persona.id().to_owned(),
                        PersonaAutoTaskLimits {
                            concurrent: definition.auto_tasks_concurrent,
                            per_hour: definition.auto_tasks_per_hour,
                        },
                    )
                })
            })
            .collect();
        AutoTaskLimits {
            per_persona: settings.per_persona,
            total: settings.total,
            per_hour: settings.per_hour,
            personas,
        }
    }

    /// `persona`'s composition from `roster`, with the host's grants and file confinement.
    /// With its memory on, the contract carries the persona's remembered facts after its role.
    /// The model clients of `persona`: while it keeps to its own model, nothing is sent to
    /// another, whoever builds the request.
    pub(crate) fn gated_cache(&self, persona: &Persona) -> Arc<ClientCache> {
        let (host, persona) = (Arc::clone(&self.introspected), persona.clone());
        Arc::new(ClientCache::gated(Gate(Arc::new(
            move |reader, model| match host.get().and_then(std::sync::Weak::upgrade) {
                Some(core) => core.may_read(&persona, reader, model),
                // Before the host is built nothing is sent; after it is gone neither.
                None => Err("Bosco s’arrête : rien n’est envoyé.".to_owned()),
            },
        ))))
    }

    /// Whether `reader`'s `model` may read what `persona` reads, or why not; `true` when the
    /// persona keeps to it.
    fn may_read(&self, persona: &Persona, reader: &Reader, model: &str) -> Result<bool, String> {
        let live = self.live.current();
        let Some(definition) = live.definition(persona).filter(|d| d.only_model) else {
            return Ok(false);
        };
        let only = self
            .model_view(persona, definition)
            .effective
            .unwrap_or_default();
        let resolved = ModelsConfig::load(&self.dirs.models_path())
            .ok()
            .and_then(|models| models.resolve(&only).ok());
        if resolved.is_some_and(|resolved| {
            let key = withnav_harness::provider::auth::resolve_key(
                &self.dirs.config_dir,
                &resolved.provider_name,
                resolved.provider.api_key_env.as_deref(),
            );
            resolved.model.model == model
                && key.is_ok_and(|key| Reader::new(&resolved.provider, &key) == *reader)
        }) {
            return Ok(true);
        }
        Err(format!(
            "« {} » n’est lu que par son modèle ({only}) : rien n’est envoyé à un autre. Commencez \
             une nouvelle conversation, ou choisissez à nouveau l’autre modèle et confirmez.",
            persona.id()
        ))
    }

    pub(crate) fn composition(&self, roster: &Roster, persona: &Persona) -> Arc<HostComposition> {
        let mut host = service_composition(
            roster,
            persona,
            Arc::clone(&self.grants),
            self.files(persona),
        );
        if let Some(definition) = roster.definition(persona).filter(|d| d.only_model) {
            let own = self.model_view(persona, definition).effective;
            // With no model at all, the empty name resolves to none: nothing else reads.
            Arc::make_mut(&mut host).only_model = Some(own.unwrap_or_default());
        }
        if !self.memory_read.load(std::sync::atomic::Ordering::Acquire)
            || !roster.definition(persona).is_some_and(|d| d.memory)
        {
            return host;
        }
        let facts = self.facts.read().unwrap_or_else(|e| e.into_inner());
        let Some(block) = facts
            .get(persona)
            .and_then(|facts| crate::persona_memory::block(persona, facts))
        else {
            return host;
        };
        let mut host = (*host).clone();
        host.contract = Arc::from(format!("{}\n\n{block}", host.contract));
        Arc::new(host)
    }
}

/// Whether conversation `id`, whose stored summary is `summary`, may be continued in
/// `workspace`: a root conversation stored there may, one that is not stored starts anew (the
/// caller creates it), and one stored elsewhere (the persona's root was moved), a child, or one
/// whose summary cannot be read is refused before anything is resumed.
fn check_continuation(
    id: SessionId,
    summary: Result<withnav_harness::session::SessionMetadata, ServerError>,
    workspace: &std::path::Path,
) -> Result<(), HostError> {
    let refused = |error: ServerError| Err(HostError::NotStarted(Box::new(error.into())));
    match summary {
        Ok(summary)
            if summary.parent_session_id.is_some()
                || std::path::Path::new(&summary.workspace) != workspace =>
        {
            refused(ServerError::SessionNotFound(id.to_string()))
        }
        Ok(_) | Err(ServerError::SessionNotFound(_)) => Ok(()),
        Err(error) => refused(error),
    }
}

/// The session hook of every persona service. A persona's sessions, fresh, resumed or children,
/// may write in its root alone: the harness's scratch folders and the system temporary folders,
/// where a native write would run without the permission flow, are taken away, so a write
/// anywhere else goes through the full decision. The Coordinator's hook also installs its
/// engine tools.
struct PersonaHooks {
    /// The persona's root, resolved.
    root: LiveRoot,
    engine: Option<crate::engine_tools::EngineHooks>,
    /// The Coordinator's: where its introspection tools read the host.
    introspection: Option<crate::introspection::HostCell>,
    /// The Coordinator's: the engine its delegations' tasks are kept in.
    delegation: Option<Engine>,
    /// The persona and where its `memory_remember` and its displays find the host.
    persona: Persona,
    memory: crate::introspection::HostCell,
    /// The engine whose callable workflows the persona's workflow tools read and call.
    workflows: Engine,
}

impl std::fmt::Debug for PersonaHooks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersonaHooks")
            .field("root", &self.root)
            .field("engine", &self.engine)
            .field("delegation", &self.delegation.is_some())
            .finish_non_exhaustive()
    }
}

impl SessionHooks for PersonaHooks {
    fn configure_actor(&self, _editor: bool, _actor: &mut AgentActor) {}

    /// The call ids the gate noted for a root session are dropped when it ends. A child session
    /// is configured and gated under its own id, and a call takes its noted id at once, so a
    /// child leaves nothing behind.
    fn started(
        &self,
        info: StartedSession,
        _sender: withnav_harness::session::SessionSender,
        _subscription: withnav_harness::session::Subscription,
        cancel: tokio_util::sync::CancellationToken,
    ) {
        let session = info.id.to_string();
        tokio::spawn(async move {
            cancel.cancelled().await;
            crate::workflow_tools::forget_session(&session);
        });
    }

    fn configure_session_actor(&self, session: &StartedSession, actor: &mut AgentActor) {
        actor.tool_context.writable_roots = vec![folder_of(&self.root)];
        actor.scratch_roots.clear();
        actor.permission_dirs.temp.clear();
        if let Some(engine) = &self.engine {
            engine.configure_session_actor(session, actor);
        }
        crate::memory_tool::install(&self.memory, &self.persona, session, actor);
        crate::workflow_tools::install(&self.workflows, &self.persona, session, actor);
        crate::displays::tool::install(&self.memory, &self.persona, session, actor);
        if let Some(host) = &self.introspection {
            crate::introspection::install(host, session, actor);
            crate::settings_tools::install(host, actor);
            crate::mcp_sheet::install(host, actor);
            if let Some(engine) = &self.delegation {
                crate::delegation::install(host, engine, session, actor);
                crate::agent_work::install(host, engine, session, actor);
                crate::mission_tools::install(engine, actor);
                crate::note_runs::install(engine, actor);
                let owner = self.engine.as_ref().is_some_and(|hooks| {
                    hooks
                        .granted(session)
                        .contains(&crate::engine_tools::WORKFLOW_PROPOSE)
                });
                // Where the owner is not, nobody answers a card nor a question.
                if owner && let Some(core) = host.get().and_then(std::sync::Weak::upgrade) {
                    let conversation = session.id.to_string();
                    crate::extensions::install(&core.extensions, &conversation, actor);
                }
            }
        }
        // Only a registry that already holds bash (granted, not read-only) gets it, under the
        // same name.
        if actor.registry.get("bash").is_some() {
            actor.registry.register(persona_bash());
        }
    }
}

/// The `bash` of a persona, in its conversations and in an approved workflow's agent step: a
/// command gets the host's path, home, temporary folder and locale, never the rest of its
/// environment, where the assistant's own credentials are.
fn persona_bash() -> Box<dyn withnav_harness::tools::Tool> {
    Box::new(withnav_harness::tools::bash::BashWithEnv::new(
        withnav_harness::mcp::config::base_env(),
    ))
}

/// The folders no persona's file tool may touch: [`AssistantDirs::protected`], and the backups
/// written from the owner's page, which hold the provider keys and every conversation.
fn protected_from_personas(dirs: &AssistantDirs, withnav: &[PathBuf]) -> Vec<PathBuf> {
    let mut protected = dirs.protected(withnav);
    protected.push(crate::backup::page_backups_dir(dirs));
    protected
}

/// The session configuration of `persona`'s service: the assistant's, with
/// `<personas_dir>/<id>` as the home its skill discovery reads `.agents/skills` from.
fn persona_config(dirs: &AssistantDirs, persona: &Persona) -> SessionConfig {
    SessionConfig {
        rules_roots: RulesRoots {
            home: Some(dirs.personas_dir.join(persona.id())),
        },
        ..dirs.session_config()
    }
}

/// The Coordinator's skills, by id, with their text. Embedded in the binary and written out at
/// every start, so an upgrade replaces them and a local edit does not survive.
pub const COORDINATOR_SKILLS: [(&str, &str); 9] = [
    (
        "extension-authoring",
        include_str!("../assets/skills/extension-authoring/SKILL.md"),
    ),
    (
        "extension-meetings",
        include_str!("../assets/skills/extension-meetings/SKILL.md"),
    ),
    (
        "extension-pages",
        include_str!("../assets/skills/extension-pages/SKILL.md"),
    ),
    (
        "display-authoring",
        include_str!("../assets/skills/display-authoring/SKILL.md"),
    ),
    (
        "workflow-authoring",
        include_str!("../assets/skills/workflow-authoring/SKILL.md"),
    ),
    (
        "workflow-tasks",
        include_str!("../assets/skills/workflow-tasks/SKILL.md"),
    ),
    (
        "workflow-triggers",
        include_str!("../assets/skills/workflow-triggers/SKILL.md"),
    ),
    (
        "workflow-steps",
        include_str!("../assets/skills/workflow-steps/SKILL.md"),
    ),
    (
        "persona-authoring",
        include_str!("../assets/skills/persona-authoring/SKILL.md"),
    ),
];

/// The skills of every persona granted the shell: running Python through `bash`, and working on
/// another machine through `ssh`.
pub const SHELL_SKILLS: [(&str, &str); 2] = [
    ("python", include_str!("../assets/skills/python/SKILL.md")),
    (
        "remote-machine",
        include_str!("../assets/skills/remote-machine/SKILL.md"),
    ),
];

/// The skills `persona` loads with `definition`: the Coordinator's, and the shell's for a persona
/// granted `bash`.
pub(crate) fn shipped_skills(
    persona: &Persona,
    definition: Option<&crate::personas::Definition>,
) -> Vec<(&'static str, &'static str)> {
    let mut skills = Vec::new();
    if persona.is_coordinator() {
        skills.extend(COORDINATOR_SKILLS);
    }
    if definition.is_some_and(|d| d.tools.iter().any(|t| t == "bash")) {
        skills.extend(SHELL_SKILLS);
    }
    skills
}

/// `<personas_dir>/<id>/.agents/skills`: the only skill folder `persona`'s sessions read.
fn skill_folder(dirs: &AssistantDirs, persona: &Persona) -> PathBuf {
    dirs.personas_dir
        .join(persona.id())
        .join(".agents")
        .join("skills")
}

/// Writes the skills `persona` loads with `definition` in its skill folder and takes out any
/// other shipped skill it held (only the shipped file: a folder holding anything else stays,
/// and the start then refuses it).
pub(crate) fn sync_skills(
    dirs: &AssistantDirs,
    persona: &Persona,
    definition: Option<&crate::personas::Definition>,
) -> Result<(), HostError> {
    let skills = skill_folder(dirs, persona);
    let io = |path: &std::path::Path, error: std::io::Error| {
        HostError::Skills(format!("cannot write {}: {error}", path.display()))
    };
    let wanted = shipped_skills(persona, definition);
    for (id, text) in &wanted {
        let dir = skills.join(id);
        crate::dirs::create_private(&dir)?;
        let path = dir.join("SKILL.md");
        let staged = dir.join(".SKILL.md.new");
        std::fs::write(&staged, text).map_err(|e| io(&staged, e))?;
        std::fs::rename(&staged, &path).map_err(|e| io(&path, e))?;
    }
    for (id, _) in COORDINATOR_SKILLS.into_iter().chain(SHELL_SKILLS) {
        let dir = skills.join(id);
        if wanted.iter().any(|(w, _)| *w == id) || !dir.exists() {
            continue;
        }
        let path = dir.join("SKILL.md");
        if path.is_file() {
            std::fs::remove_file(&path).map_err(|e| io(&path, e))?;
        }
        let _ = std::fs::remove_dir(&dir);
    }
    Ok(())
}

/// [`sync_skills`] for a persona whose definition was saved, and the validation of what it now
/// ships, so its next sessions load them: the shell's skills come and go with its `bash` grant.
pub(crate) fn resync_skills(
    dirs: &AssistantDirs,
    persona: &Persona,
    definition: &crate::personas::Definition,
    root: &std::path::Path,
) -> Result<(), HostError> {
    sync_skills(dirs, persona, Some(definition))?;
    let settings = withnav_harness::settings::load(&dirs.config_dir)
        .map_err(|e| HostError::Skills(format!("cannot read config.json: {e}")))?;
    let found = withnav_harness::agent::skills::Skills::load(
        &persona_config(dirs, persona).rules_roots,
        root,
        &settings,
    );
    validate_skills(dirs, &found, &shipped_skills(persona, Some(definition)))
}

/// Lets Bosco's own tools run without a question at each call: the Coordinator's to look, write
/// drafts and try extensions, to read and prepare the settings, which write nothing (a card
/// showing their raw arguments stood before the owner's sheet, trial of 2026-12-24; ten
/// questions hid the one card that decides, trial of 2026-12-23), and to read the configuration
/// the owner already sees in the page. None that writes or reaches outside. The board's reads
/// still ask: an unattended turn and a kept answer count on the owner's own rule for them. Each is an ordinary
/// permission rule, seen and withdrawn in Administration › Droits, under a written `deny`; one
/// the owner withdrew is not written again. The tool that lets a trial reach his home network or
/// carry a secret has none: he answers it each time.
fn allow_own_tools(dirs: &AssistantDirs) -> Result<(), HostError> {
    use withnav_harness::permission::rules::{Effect, RuleFilter, RuleOrigin, RuleScope};
    let failed = |e: withnav_harness::permission::store::Error| {
        HostError::Skills(format!("the rules of Bosco's own tools: {e}"))
    };
    let store = withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir)
        .map_err(failed)?;
    let filter = RuleFilter {
        include_revoked: true,
        scope: None,
    };
    let known = store.list(&filter).map_err(failed)?;
    let coordinator = RuleScope::Agent(Persona::Coordinator.id().to_owned());
    let tools = crate::extensions::TOOLS
        .into_iter()
        .filter(|tool| !crate::extensions::OWNER_ASKED.contains(tool))
        .chain(crate::settings_tools::TOOLS)
        .chain(crate::mcp_sheet::TOOLS)
        .map(|tool| (tool, coordinator.clone()))
        // The reads are global, the weakest scope, so a `deny` written at any scope wins; who
        // holds each is still decided by the grants.
        .chain(
            [
                crate::introspection::PERSONAS_LIST,
                crate::introspection::MODELS_LIST,
                crate::introspection::MCP_SERVERS,
                crate::mission_tools::MISSIONS_READ,
            ]
            .map(|tool| (tool, RuleScope::Global)),
        );
    for (tool, scope) in tools {
        if known.iter().any(|rule| rule.action == tool) {
            continue;
        }
        store
            .add(tool, "*", Effect::Allow, scope, RuleOrigin::Manual)
            .map_err(failed)?;
    }
    Ok(())
}

/// Writes each persona's shipped skills ([`sync_skills`]), then checks for every
/// conversational persona that the harness's skill discovery, run as for its sessions (in its
/// root, with its definitions folder as home), finds exactly them, and records their
/// validation. Anything else (a `skills.paths` entry in `config.json`, a skill dropped in a root
/// or in a persona's skill folder) refuses the start rather than offering a persona
/// instructions nobody vetted.
fn install_skills(
    dirs: &AssistantDirs,
    roster: &Roster,
    roots: &BTreeMap<Persona, PathBuf>,
) -> Result<(), HostError> {
    for persona in roots.keys() {
        sync_skills(dirs, persona, roster.definition(persona))?;
    }
    let settings = withnav_harness::settings::load(&dirs.config_dir)
        .map_err(|e| HostError::Skills(format!("cannot read config.json: {e}")))?;
    // A configured skills folder is a discovery root of every persona's sessions: an empty one
    // today would offer whatever is dropped there later. Only an empty list is accepted.
    if let Some(paths) = settings.skills_paths()
        && paths.as_array().is_none_or(|paths| !paths.is_empty())
    {
        return Err(HostError::Skills(format!(
            "config.json sets skills.paths to {paths}; personas load only their shipped skills, \
             so remove skills.paths"
        )));
    }
    for (persona, root) in roots {
        let found = withnav_harness::agent::skills::Skills::load(
            &persona_config(dirs, persona).rules_roots,
            root,
            &settings,
        );
        let mut names: Vec<_> = found.listed().iter().map(|s| s.name.clone()).collect();
        names.sort();
        let shipped = shipped_skills(persona, roster.definition(persona));
        let mut expected: Vec<_> = shipped.iter().map(|(id, _)| id.to_string()).collect();
        expected.sort();
        if names != expected || found.len() != expected.len() {
            return Err(HostError::Skills(format!(
                "{} would see skills {names:?}, expected {expected:?}; remove skills.paths from \
                 config.json and any skill folder from {}",
                persona.id(),
                root.display()
            )));
        }
        validate_skills(dirs, &found, &shipped)?;
    }
    Ok(())
}

/// The digest the harness gives a skill directory holding only `SKILL.md` with `text`: the
/// same framing as its skill snapshot (length-prefixed relative path, then length-prefixed
/// bytes, per file in path order).
fn shipped_digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let path = "SKILL.md";
    hasher.update((path.len() as u64).to_be_bytes());
    hasher.update(path.as_bytes());
    hasher.update((text.len() as u64).to_be_bytes());
    hasher.update(text.as_bytes());
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

/// Records the owner's validation of each shipped skill of a persona, bound to its location and
/// to the digest of the exact bytes embedded in this binary. Installing the binary is the
/// owner's approval of what it ships; a directory holding anything more than the shipped file
/// has another digest and refuses the start, so the validation never covers foreign content.
/// A validation of the same content the owner revoked stays revoked: the persona is then
/// refused the skill rather than re-approved behind the owner's back.
pub(crate) fn validate_skills(
    dirs: &AssistantDirs,
    found: &withnav_harness::agent::skills::Skills,
    shipped: &[(&str, &str)],
) -> Result<(), HostError> {
    if shipped.is_empty() {
        return Ok(());
    }
    use withnav_harness::permission::store::PermissionStore;
    use withnav_harness::permission::validation::ValidationKind;
    let failed = |e: withnav_harness::permission::store::Error| {
        HostError::Skills(format!("skill validation: {e}"))
    };
    let store = PermissionStore::open(&dirs.data_dir).map_err(failed)?;
    let existing = store.list_validations().map_err(failed)?;
    for &(id, text) in shipped {
        let snapshot = found.snapshot(id).map_err(HostError::Skills)?;
        let shipped = shipped_digest(text);
        if snapshot.hash != shipped {
            return Err(HostError::Skills(format!(
                "{} holds more than the shipped skill {id}; remove the extra files",
                snapshot.location
            )));
        }
        let revoked = existing.iter().any(|v| {
            v.kind == ValidationKind::Skill
                && v.location == snapshot.location
                && v.content_sha256 == shipped
                && v.revoked_at.is_some()
        });
        if !revoked {
            store
                .validate(ValidationKind::Skill, id, &snapshot.location, &shipped)
                .map_err(failed)?;
        }
    }
    Ok(())
}

/// `persona`'s composition, with the configured default agent ([`crate::profile::AGENT`]) as a
/// second name for the persona's own agent. Every service reads the assistant's one
/// `config.json`, whose `default_agent` must exist in each roster for sessions to start and for
/// a persona without its own model assignment to fall back to the default agent's model. The
/// alias has the persona's own prompt; the contract and the tool ceiling belong to the service,
/// so nothing of another persona or of the mail assistant comes with it. Sessions are always
/// created as the persona's agent.
pub(crate) fn service_composition(
    roster: &Roster,
    persona: &Persona,
    grants: Arc<dyn PersonaGrants>,
    files: Option<Arc<Confinement>>,
) -> Arc<HostComposition> {
    let mut host = (*roster.composition(persona, grants, files)).clone();
    // Callable workflows come and go with the owner's approvals, so their tools cannot be named
    // here; a persona that may call none never has them registered.
    host.tools = crate::workflow_tools::widen(host.tools);
    if let Some(agents) = &host.agents {
        let own = agents
            .get(persona.id())
            .expect("a persona's roster has its agent")
            .clone();
        let alias = AgentDefinition {
            id: AgentId::parse(crate::profile::AGENT).expect("a valid agent id"),
            ..(*own).clone()
        };
        host.agents = Some(Arc::new(Agents::from_definitions([(*own).clone(), alias])));
    }
    Arc::new(host)
}

#[cfg(test)]
#[path = "persona_files_tests.rs"]
mod files_tests;

#[cfg(test)]
mod tests {
    // Given the owner's home
    // When the folders closed to personas are listed
    // Then the page's backups are among them
    #[test]
    fn personas_cannot_touch_the_page_backups() {
        let root = tempfile::tempdir().unwrap();
        let dirs = crate::AssistantDirs::under(root.path()).unwrap();
        assert!(super::protected_from_personas(&dirs, &[]).contains(&root.path().join("backups")));
    }

    use super::*;
    use crate::personas::CONVERSATIONAL;
    use serde_json::json;

    #[test]
    fn each_service_composition_is_its_personas_alone() {
        let roster = Arc::new(Roster::builtin());
        for persona in CONVERSATIONAL {
            let host = service_composition(&roster, &persona, roster.clone(), None);
            let own = roster.composition(&persona, roster.clone(), None);
            assert!(host.gate.is_some());
            assert_eq!(host.contract, own.contract);
            assert_eq!(host.tools, crate::workflow_tools::widen(own.tools.clone()));
            let agents = host.agents.as_ref().unwrap();
            let names: Vec<_> = agents.all().map(|a| a.id.to_string()).collect();
            assert_eq!(names.len(), 2, "{names:?}");
            let alias = agents.get(crate::profile::AGENT).unwrap();
            assert_eq!(alias.prompt, agents.get(persona.id()).unwrap().prompt);
            for other in CONVERSATIONAL.into_iter().filter(|p| *p != persona) {
                assert!(agents.get(other.id()).is_none());
            }
        }
    }

    fn home() -> (tempfile::TempDir, AssistantDirs, Engine) {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
        dirs.create().unwrap();
        let engine = Engine::open(dirs.engine_db()).unwrap();
        (root, dirs, engine)
    }

    fn validations(
        dirs: &AssistantDirs,
    ) -> Vec<withnav_harness::permission::validation::Validation> {
        withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir)
            .unwrap()
            .list_validations()
            .unwrap()
    }

    // Given a fresh home
    // When the persona host starts twice
    // Then only the Coordinator's sessions find its shipped skills, under its definitions
    //   folder, validated once for each exact content; no root holds a skill
    #[tokio::test]
    async fn the_shipped_skill_is_installed_and_validated_for_the_coordinator_only() {
        let (_root, dirs, engine) = home();
        for _ in 0..2 {
            let host = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
            host.close().await;
        }
        let host = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
        let settings = withnav_harness::settings::load(&dirs.config_dir).unwrap();
        for persona in CONVERSATIONAL {
            assert_eq!(
                host.workspace(&persona),
                dirs.persona_roots.join(persona.id())
            );
            let found = withnav_harness::agent::skills::Skills::load(
                &persona_config(&dirs, &persona).rules_roots,
                &host.workspace(&persona),
                &settings,
            );
            assert_eq!(found.is_empty(), !persona.is_coordinator(), "{persona:?}");
            if persona.is_coordinator() {
                let mut names: Vec<_> = found.listed().iter().map(|s| s.name.clone()).collect();
                names.sort();
                assert_eq!(
                    names,
                    [
                        "display-authoring",
                        "extension-authoring",
                        "extension-meetings",
                        "extension-pages",
                        "persona-authoring",
                        "workflow-authoring",
                        "workflow-steps",
                        "workflow-tasks",
                        "workflow-triggers",
                    ],
                    "{persona:?}"
                );
            }
            assert!(
                std::fs::read_dir(host.workspace(persona))
                    .unwrap()
                    .next()
                    .is_none()
            );
        }
        host.close().await;
        let all = validations(&dirs);
        assert_eq!(all.len(), COORDINATOR_SKILLS.len(), "{all:?}");
        for (id, text) in COORDINATOR_SKILLS {
            let validation = all.iter().find(|v| v.name == id).unwrap();
            assert!(
                validation
                    .location
                    .starts_with(&dirs.personas_dir.join("coordinator").display().to_string()),
                "{}",
                validation.location
            );
            assert_eq!(validation.content_sha256, shipped_digest(text));
        }
    }

    // Given a fresh home
    // When only the Coordinator is started
    // Then it alone has a service and a conversation database, in its own workspace with its
    //   validated skill, and closing the host drains it
    #[tokio::test]
    async fn starting_the_coordinator_alone_opens_nothing_of_the_other_personas() {
        let (_root, dirs, engine) = home();
        let host = PersonaHost::start_only(
            &dirs,
            None,
            &[Persona::Coordinator],
            &engine,
            Presence::Owner,
        )
        .unwrap();
        for persona in CONVERSATIONAL {
            assert_eq!(
                host.service(&persona).is_some(),
                persona.is_coordinator(),
                "{persona:?}"
            );
            assert_eq!(
                dirs.data_dir
                    .join(format!("personas/{}.db", persona.id()))
                    .exists(),
                persona.is_coordinator(),
                "{persona:?}"
            );
        }
        assert_eq!(
            host.workspace(Persona::Coordinator),
            dirs.persona_roots.join("coordinator")
        );
        assert_eq!(validations(&dirs).len(), COORDINATOR_SKILLS.len());
        let service = host.service(Persona::Coordinator).unwrap().clone();
        let id = service
            .create_session_as(
                &host.workspace(Persona::Coordinator),
                None,
                false,
                Some(Persona::Coordinator.id()),
            )
            .await;
        host.close().await;
        if let Ok(id) = id {
            assert!(service.session_handle(id).is_none());
        }
    }

    // Given a home serving only the Coordinator
    // When the owner turns automatic tasks on for the Coordinator, then off, and turns them on
    //   for the unserved Budget
    // Then the accessor lists only the served persona while its live definition has them on,
    //   never Budget, and lists nothing after it is turned off, with no restart
    #[tokio::test]
    async fn automatic_task_personas_are_the_served_ones_switched_on() {
        let (_root, dirs, engine) = home();
        let host = PersonaHost::start_only(
            &dirs,
            None,
            &[Persona::Coordinator],
            &engine,
            Presence::Owner,
        )
        .unwrap();
        assert!(host.core.auto_task_personas().is_empty());
        let editor = host.editor();

        let mut coordinator = editor.view(&Persona::Coordinator).await.unwrap().as_edit();
        coordinator.auto_tasks = Some(true);
        let saved = editor
            .save(&Persona::Coordinator, coordinator)
            .await
            .unwrap();
        assert!(saved.auto_tasks);
        assert_eq!(
            host.core.auto_task_personas(),
            vec!["coordinator".to_owned()]
        );

        let mut budget = editor.view(&Persona::Budget).await.unwrap().as_edit();
        budget.auto_tasks = Some(true);
        let saved = editor.save(&Persona::Budget, budget).await.unwrap();
        assert!(saved.auto_tasks);
        assert_eq!(
            host.core.auto_task_personas(),
            vec!["coordinator".to_owned()]
        );

        let mut coordinator = editor.view(&Persona::Coordinator).await.unwrap().as_edit();
        coordinator.auto_tasks = Some(false);
        let saved = editor
            .save(&Persona::Coordinator, coordinator)
            .await
            .unwrap();
        assert!(!saved.auto_tasks);
        assert!(host.core.auto_task_personas().is_empty());
        host.close().await;
    }

    // Given a running host
    // When the owner's limits of automatic tasks are saved
    // Then the next look at the board counts with them
    #[tokio::test]
    async fn the_saved_limits_of_automatic_tasks_are_in_effect_at_once() {
        let (_root, dirs, engine) = home();
        let host = PersonaHost::start_only(
            &dirs,
            None,
            &[Persona::Coordinator],
            &engine,
            Presence::Owner,
        )
        .unwrap();
        std::fs::write(
            dirs.config_dir.join(crate::dirs::SETTINGS_FILE),
            r#"{"auto_tasks":{"per_persona":3,"total":7,"per_hour":9}}"#,
        )
        .unwrap();
        let limits = host.core.auto_task_limits(&host.roster());
        assert_eq!(
            (limits.per_persona, limits.total, limits.per_hour),
            (3, 7, 9)
        );
        host.close().await;
    }

    // Given a home whose Coordinator skill folder holds only an earlier workflow-authoring skill,
    //   with stale content
    // When the persona host starts
    // Then every shipped skill is written with its embedded content, the stale file replaced,
    //   and each recorded as validated for the Coordinator
    #[tokio::test]
    async fn upgrading_a_home_that_already_had_one_shipped_skill_installs_all_of_them() {
        let (_root, dirs, engine) = home();
        let old = dirs
            .personas_dir
            .join("coordinator/.agents/skills/workflow-authoring");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(
            old.join("SKILL.md"),
            "---\nname: workflow-authoring\ndescription: old\n---\nold text\n",
        )
        .unwrap();
        let host = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
        let skills = dirs.personas_dir.join("coordinator/.agents/skills");
        let mut names: Vec<String> = std::fs::read_dir(&skills)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "display-authoring",
                "extension-authoring",
                "extension-meetings",
                "extension-pages",
                "persona-authoring",
                "workflow-authoring",
                "workflow-steps",
                "workflow-tasks",
                "workflow-triggers",
            ],
            "{names:?}"
        );
        for (id, text) in COORDINATOR_SKILLS {
            assert_eq!(
                std::fs::read_to_string(skills.join(id).join("SKILL.md")).unwrap(),
                text,
                "{id}"
            );
        }
        assert_eq!(validations(&dirs).len(), COORDINATOR_SKILLS.len());
        host.close().await;
    }

    // Given a file added next to one of the shipped skills, or a configured skills path
    // When the persona host starts
    // Then it refuses, and validates nothing
    #[tokio::test]
    async fn foreign_skill_content_refuses_the_start() {
        let (_root, dirs, engine) = home();
        PersonaHost::start(&dirs, None, &engine, Presence::Owner)
            .unwrap()
            .close()
            .await;
        for (id, _) in COORDINATOR_SKILLS {
            let extra = dirs
                .personas_dir
                .join(format!("coordinator/.agents/skills/{id}/extra.md"));
            std::fs::write(&extra, "do something else").unwrap();
            assert!(
                matches!(
                    PersonaHost::start(&dirs, None, &engine, Presence::Owner),
                    Err(HostError::Skills(_))
                ),
                "{id}"
            );
            std::fs::remove_file(&extra).unwrap();
        }

        let (_root, dirs, engine) = home();
        let other = dirs.data_dir.join("other-skills/rogue");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            other.join("SKILL.md"),
            "---\nname: rogue\ndescription: Not shipped.\n---\nDo things.",
        )
        .unwrap();
        std::fs::write(
            dirs.config_dir.join("config.json"),
            json!({"skills": {"paths": [other.parent().unwrap()]}}).to_string(),
        )
        .unwrap();
        assert!(matches!(
            PersonaHost::start(&dirs, None, &engine, Presence::Owner),
            Err(HostError::Skills(why)) if why.contains("skills.paths")
        ));
        assert!(validations(&dirs).is_empty());
    }

    // Given config.json naming an empty skills folder, or a malformed skills.paths
    // When the persona host starts
    // Then it refuses: a configured discovery root would stay open to skills later, and only an
    //   empty list is accepted
    #[tokio::test]
    async fn a_configured_skills_path_refuses_the_start_even_empty() {
        for case in 0..4 {
            let (root, dirs, engine) = home();
            let empty = root.path().join("empty-skills");
            std::fs::create_dir_all(&empty).unwrap();
            // Built as JSON values, so a path with backslashes is written escaped.
            let paths = [json!([empty]), json!(empty), json!({"a": 1}), json!([])][case].clone();
            std::fs::write(
                dirs.config_dir.join("config.json"),
                json!({"skills": {"paths": paths}}).to_string(),
            )
            .unwrap();
            let started = PersonaHost::start(&dirs, None, &engine, Presence::Owner);
            if paths == json!([]) {
                started.unwrap().close().await;
            } else {
                assert!(
                    matches!(&started, Err(HostError::Skills(why)) if why.contains("skills.paths")),
                    "{paths}: {:?}",
                    started.as_ref().err()
                );
            }
        }
    }

    // Given a skill dropped in a persona's root, or in another persona's skill folder
    // When the persona host starts, even for the Coordinator alone
    // Then it refuses, naming the persona
    #[tokio::test]
    async fn a_skill_outside_the_shipped_folder_refuses_the_start() {
        let skill = "---\nname: rogue\ndescription: Not shipped.\n---\nDo things.";
        for place in [
            "personas/budget/.agents/skills/rogue",
            "personas/coordinator/.agents/skills/rogue",
            "config/personas/ops/.agents/skills/rogue",
        ] {
            let (root, dirs, engine) = home();
            let dir = root.path().join("assistant").join(place);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("SKILL.md"), skill).unwrap();
            let Err(HostError::Skills(why)) = PersonaHost::start_only(
                &dirs,
                None,
                &[Persona::Coordinator],
                &engine,
                Presence::Owner,
            ) else {
                panic!("{place} was accepted");
            };
            assert!(why.contains("rogue"), "{place}: {why}");
        }
    }

    // Given a started host, then the owner's edit of Budget's definition
    // When the host starts again
    // Then Budget's sessions run with the edited contract and tools, the others unchanged
    #[tokio::test]
    async fn an_edited_definition_applies_at_the_next_start() {
        let (_root, dirs, engine) = home();
        let host = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
        let before = host.composition(Persona::Coordinator);
        host.close().await;
        std::fs::write(
            crate::personas::definition_file(&dirs.personas_dir, Persona::Budget),
            "---\ndescription: Counts\ntools:\n  ask: true\n---\nCount twice.\n",
        )
        .unwrap();
        let host = PersonaHost::start(&dirs, None, &engine, Presence::Owner).unwrap();
        let budget = host.composition(Persona::Budget);
        assert_eq!(budget.contract.as_ref(), "Count twice.");
        assert!(budget.permits("ask"));
        assert_eq!(host.composition(Persona::Coordinator).tools, before.tools);
        host.close().await;
    }

    // Given a request to start mail extraction as a conversational persona
    // When the persona host starts
    // Then it refuses rather than silently starting nothing for it
    #[tokio::test]
    async fn a_persona_without_a_root_cannot_be_started() {
        let (_root, dirs, engine) = home();
        assert!(
            PersonaHost::start_only(
                &dirs,
                None,
                &[Persona::Extraction],
                &engine,
                Presence::Owner
            )
            .is_err()
        );
    }

    // Given an invalid definition, or a root inside a Git checkout
    // When the persona host starts
    // Then it refuses naming the definition file, before any service runs
    #[tokio::test]
    async fn an_invalid_definition_or_root_refuses_the_start() {
        let (root, dirs, engine) = home();
        let checkout = root.path().join("checkout");
        std::fs::create_dir_all(checkout.join(".git")).unwrap();
        let ops = crate::personas::definition_file(&dirs.personas_dir, Persona::Ops);
        for text in [
            "---\ntools:\n  request_secret: true\n---\nPlan.".to_owned(),
            format!("---\nroot: {}\n---\nPlan.", checkout.join("ops").display()),
        ] {
            std::fs::create_dir_all(&dirs.personas_dir).unwrap();
            std::fs::write(&ops, &text).unwrap();
            let started = PersonaHost::start_below(
                &dirs,
                None,
                None,
                &engine,
                LIVE,
                Some(root.path()),
                Presence::Owner,
            );
            let Err(HostError::Definition(error)) = started else {
                panic!("{text} was accepted");
            };
            assert_eq!(error.file, ops, "{error}");
        }
        assert!(!dirs.data_dir.join("personas/coordinator.db").exists());
    }

    // Given the owner revoked the shipped skill's validation
    // When the persona host starts again
    // Then the validation stays revoked
    #[tokio::test]
    async fn a_revoked_validation_is_not_renewed() {
        let (_root, dirs, engine) = home();
        PersonaHost::start(&dirs, None, &engine, Presence::Owner)
            .unwrap()
            .close()
            .await;
        let store =
            withnav_harness::permission::store::PermissionStore::open(&dirs.data_dir).unwrap();
        let id = validations(&dirs)[0].id;
        assert!(store.revoke_validation(id).unwrap());
        PersonaHost::start(&dirs, None, &engine, Presence::Owner)
            .unwrap()
            .close()
            .await;
        let all = validations(&dirs);
        assert_eq!(all.len(), COORDINATOR_SKILLS.len());
        assert!(
            all.iter()
                .find(|v| v.id == id)
                .unwrap()
                .revoked_at
                .is_some()
        );
    }

    // Given a conversation id whose stored summary is missing, or cannot be read
    // When the host decides whether it may be continued
    // Then a missing one starts a new conversation, and a read error is returned, never a
    //   resume that skipped the folder check
    #[test]
    fn only_a_missing_summary_falls_back_to_a_new_conversation() {
        let id = ulid::Ulid::generate();
        let workspace = std::path::Path::new("/r");
        assert!(matches!(
            check_continuation(
                id,
                Err(ServerError::SessionNotFound(id.to_string())),
                workspace
            ),
            Ok(())
        ));
        assert!(
            check_continuation(id, Err(ServerError::History("locked".into())), workspace).is_err()
        );
    }

    #[test]
    fn the_owner_source_is_the_owners_in_the_harness() {
        assert!(withnav_client_api_is_captain(OWNER_SOURCE));
    }

    fn withnav_client_api_is_captain(source: &str) -> bool {
        withnav_harness::bus::command::Command {
            command_id: ulid::Ulid::generate(),
            session_id: ulid::Ulid::generate(),
            source_actor_id: source.into(),
            target_actor_id: withnav_harness::bus::event::ROOT_ACTOR_ID.into(),
            mode: withnav_harness::bus::command::DeliveryMode::NextTurn,
            content: vec![],
            created_at: std::time::SystemTime::now(),
        }
        .from_captain()
    }
}
