//! Serving the personas: Bosco starts one session service per persona, takes an edited sheet or a
//! moved folder into service while it runs, and retires or closes them. Each service has its own
//! composition, conversation database (`<data>/personas/<id>.db`) and MCP servers: the harness
//! applies one composition to every session of a service, so this is what keeps one persona's
//! contract and tools out of another's. A conversation is reached in its persona's folder: one
//! moved from the page takes its conversations, one moved by hand leaves them.
//!
//! The owner's words enter a session only as [`OwnerText`], built after the channel
//! authenticated him.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use assistant_engine::{AutoTaskLimits, Engine, PersonaAutoTaskLimits};
use withnav_client_api::command::ContentBlock;
use withnav_harness::agent::definitions::{AgentDefinition, AgentId, Agents};
use withnav_harness::agent::host::HostComposition;
use withnav_harness::agent::instructions::RulesRoots;
use withnav_harness::error::ServerError;
use withnav_harness::provider::config::ModelsConfig;
use withnav_harness::provider::openai::{ClientCache, Gate, Reader};
use withnav_harness::session::{Service, SessionConfig, SessionId};

use crate::dirs::AssistantDirs;
use crate::grants::{Confinement, PersonaGrants, Served};
use crate::host::{HostError, submit};
use crate::persona_mcp::PersonaService;
use crate::personas::{Persona, Roster};
use crate::session_tools::SessionTools;
use crate::shipped_skills::install_skills;

/// The personas being served, each by its own session service.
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
    running: RwLock<BTreeMap<Persona, Running>>,
    /// Whether a persona created from now on is served: not by a host started for some alone.
    pub(crate) serves_new: bool,
    /// Filled once the host exists: Bosco's own tools read it through a weak reference, so its
    /// services (which hold the hooks) never keep the host alive.
    pub(crate) introspected: crate::introspection::HostCell,
    pub(crate) model: Option<String>,
    /// Where every persona service's gate reads the persona's grants.
    pub(crate) grants: Arc<dyn PersonaGrants>,
    /// WithNav's folders and the `.git` search bound the roots were checked against.
    pub(crate) withnav: Vec<PathBuf>,
    pub(crate) boundary: Option<PathBuf>,
    /// Held across an edit's check, write and installation, so two edits never interleave.
    pub(crate) edits: Arc<tokio::sync::Mutex<()>>,
    /// Held over a proposal being kept or answered, so that one is applied once.
    pub(crate) proposals: tokio::sync::Mutex<()>,
    /// How many times each persona's tools were asked to change: a preparation another one has
    /// overtaken is given up.
    wanted: std::sync::Mutex<HashMap<Persona, u64>>,
    /// What the declared MCP servers offer, for the owner's editor; started at its first read.
    pub(crate) catalog: tokio::sync::Mutex<Option<crate::persona_editor::Catalog>>,
    /// The extensions Bosco writes and the owner approves.
    pub(crate) extensions: Arc<crate::extensions::Extensions>,
    /// The works entrusted to outside agents running here.
    pub(crate) agent_runs: crate::agent_work::AgentRuns,
    /// The kept displays being read again now.
    pub(crate) refreshing: crate::displays::refresh::Running,
    /// Marked when a conversation of a persona has something new: Telegram follows them.
    pub(crate) news: tokio::sync::watch::Sender<()>,
}

/// A persona being served.
#[derive(Clone)]
pub(crate) struct Running {
    pub(crate) service: Service,
    pub(crate) root: LiveRoot,
    pub(crate) served: Served,
}

/// A persona's folder as it is now: read by its session hooks when a session is built.
pub(crate) type LiveRoot = Arc<RwLock<PathBuf>>;

/// The folder a [`LiveRoot`] holds now.
pub(crate) fn folder_of(root: &LiveRoot) -> PathBuf {
    root.read().unwrap_or_else(|e| e.into_inner()).clone()
}

impl PersonaHost {
    /// Starts one service per persona over `<data>/personas/<persona>.db`. `model` overrides
    /// every persona's model; without it a persona uses the model `config.json` assigns to its
    /// agent, then the `model` its definition names, then the default agent's (`assistant`).
    /// Bosco's engine tools work on `engine`.
    pub fn start(
        dirs: &AssistantDirs,
        model: Option<String>,
        engine: &Engine,
    ) -> Result<Self, HostError> {
        Self::start_below(dirs, model, None, engine, LIVE, None)
    }

    /// [`PersonaHost::start`] for `personas` alone: the others get no service, so nothing of
    /// their composition, conversation database or MCP servers is opened. Every definition, root
    /// and skill folder is checked whichever personas start.
    pub fn start_only(
        dirs: &AssistantDirs,
        model: Option<String>,
        personas: &[Persona],
        engine: &Engine,
    ) -> Result<Self, HostError> {
        Self::start_below(dirs, model, Some(personas), engine, LIVE, None)
    }

    /// [`PersonaHost::start_only`] with the persona grants read at each action from what
    /// `grants` makes of the roster, instead of the roster itself.
    pub fn start_with(
        dirs: &AssistantDirs,
        model: Option<String>,
        personas: &[Persona],
        engine: &Engine,
        grants: impl FnOnce(Arc<Roster>) -> Arc<dyn PersonaGrants>,
    ) -> Result<Self, HostError> {
        Self::start_below(dirs, model, Some(personas), engine, Some(grants), None)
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
        boundary: Option<&Path>,
    ) -> Result<Self, HostError> {
        dirs.create()?;
        let roster = Arc::new(Roster::load(&dirs.personas_dir)?);
        // Every persona of the roster, built-in or added by the owner.
        let all: Vec<Persona> = roster.personas().cloned().collect();
        // Recorded before anything can change a definition, so that a tool removed later is
        // never taken for a new one.
        if let Err(error) =
            crate::persona_update::updates(&dirs.config_dir, &dirs.personas_dir, &all)
        {
            tracing::warn!(%error, "what updates bring to the personas is not recorded");
        }
        let live = Arc::new(LiveRoster::reading_agents(
            Arc::clone(&roster),
            dirs.config_dir.clone(),
        ));
        let withnav = crate::dirs::withnav_dirs();
        let roots = roster.roots_below(dirs, &withnav, boundary)?;
        let grants = match grants {
            Some(grants) => grants(Arc::clone(&roster)),
            None => Arc::clone(&live) as Arc<dyn PersonaGrants>,
        };
        // A proposed workflow links to one of the host's conversational personas, whichever of
        // them get a service in this process.
        engine.set_personas(roster.personas().map(Persona::id));
        crate::dirs::create_private(&dirs.data_dir.join("personas"))?;
        install_skills(dirs, &roster, &roots)?;
        crate::extensions::allow_work(&dirs.data_dir)
            .map_err(|e| HostError::Skills(format!("the rules of Bosco's own tools: {e}")))?;
        let core = Arc::new(HostCore {
            dirs: dirs.clone(),
            engine: engine.clone(),
            live,
            running: Default::default(),
            serves_new: personas.is_none(),
            introspected: Default::default(),
            model,
            grants,
            withnav,
            boundary: boundary.map(Path::to_path_buf),
            edits: Default::default(),
            proposals: Default::default(),
            wanted: Default::default(),
            catalog: tokio::sync::Mutex::new(None),
            extensions: Arc::new(crate::extensions::Extensions::new(
                dirs,
                engine.clone(),
                crate::n1::HostTransform::next_to_exe().worker(),
            )),
            refreshing: Default::default(),
            news: Default::default(),
            agent_runs: Default::default(),
        });
        for persona in personas.unwrap_or(&all) {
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
        core.connect_engine();
        Ok(Self { core })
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

    /// Fires the owner's scheduled scheduled tasks as they come due on `engine`, until the host is
    /// dropped: the loop `bosco serve` runs ([`crate::scheduled tasks`]).
    pub fn run_scheduled_tasks(
        &self,
        engine: Engine,
    ) -> impl std::future::Future<Output = ()> + Send + 'static {
        crate::scheduled_tasks::run_scheduled_tasks(Arc::downgrade(&self.core), engine)
    }

    /// Claims the scheduled tasks due now on `engine` and starts their turns; returns the turns.
    pub async fn fire_due_scheduled_tasks(
        &self,
        engine: &Engine,
    ) -> Vec<tokio::task::JoinHandle<()>> {
        crate::scheduled_tasks::fire_due(&self.core, engine).await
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

    /// The folder `persona`'s sessions work in: its root. Mail extraction has none.
    ///
    /// # Panics
    /// For mail extraction, which is never a conversation partner.
    pub fn workspace(&self, persona: impl std::borrow::Borrow<Persona>) -> PathBuf {
        self.core
            .root(persona.borrow())
            .expect("every served persona has a root")
    }

    /// The conversation `session` of `persona`, continued, or a new one.
    pub(crate) async fn open_conversation(
        &self,
        persona: &Persona,
        session: Option<SessionId>,
    ) -> Result<SessionId, HostError> {
        let service = self
            .service(persona)
            .ok_or_else(|| HostError::NotStarted(Box::new(HostError::StreamEnded)))?;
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
}

impl HostCore {
    /// Starts `persona`'s service of `roster`, its sessions working in `root`, and serves it.
    fn start_persona(
        &self,
        roster: &Roster,
        persona: &Persona,
        root: &Path,
    ) -> Result<(), HostError> {
        let served = Served {
            files: self.confinement(root)?,
            tasks: Default::default(),
        };
        let live_root: LiveRoot =
            Arc::new(RwLock::new(served.files.canonical_root().to_path_buf()));
        let hooks = Arc::new(SessionTools::of(self, persona, Arc::clone(&live_root)));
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
                served: served.clone(),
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
        let running = Running {
            service,
            root: live_root,
            served,
        };
        self.running
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(persona.clone(), running);
        Ok(())
    }

    /// Where `persona`'s file tools may act: its folder, never the assistant's own.
    fn confinement(&self, root: &Path) -> Result<Arc<Confinement>, HostError> {
        let protected = protected_from_personas(&self.dirs, &self.withnav);
        Ok(Arc::new(Confinement::new(root, &protected).map_err(
            |source| crate::dirs::DirsError::Create {
                path: root.to_path_buf(),
                source,
            },
        )?))
    }

    /// Gives the engine what its steps reach through the host, once the personas are served. The
    /// ports hold the host weakly, so the engine never keeps it alive.
    fn connect_engine(self: &Arc<Self>) {
        self.extensions.attach(self);
        self.engine
            .set_extensions(Arc::new(crate::extensions::Port(Arc::downgrade(
                &self.extensions,
            ))));
        let _ = self.introspected.set(Arc::downgrade(self));
        self.engine
            .set_tools(crate::persona_tools::HostTools::new(self));
        self.engine
            .set_agents(crate::persona_agents::HostAgents::new(self));
        self.engine
            .set_models(crate::decision_models::HostModels::new(
                self.dirs.config_dir.clone(),
            ));
        // The N1 worker sits next to the `bosco` executable; `available` refuses a transform
        // workflow until it is there. No in-process fallback is ever installed.
        self.engine
            .set_transform_runner(Arc::new(crate::n1::HostTransform::next_to_exe()));
        // Keeping to its own model needs the whole host to name it; no session runs yet.
        let live = self.live.current();
        for (persona, service) in self.services() {
            service.replace_composition(self.composition(&live, &persona));
        }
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
        self.live.set(Arc::clone(&roster));
        self.engine.set_personas(roster.personas().map(Persona::id));
        if let Some(service) = self.service(persona) {
            service.replace_composition(self.composition(&roster, persona));
        }
        self.engine.notify_board_changed();
        Ok(())
    }

    /// Makes `persona` work in the folder `roster` gives it, when that moved: its
    /// conversations follow, from their next message.
    pub(crate) async fn move_root(
        &self,
        roster: &Roster,
        persona: &Persona,
    ) -> Result<(), HostError> {
        let Some(running) = self.running_of(persona) else {
            return Ok(());
        };
        let roots = roster.roots_below(&self.dirs, &self.withnav, self.boundary.as_deref())?;
        let Some(root) = roots.get(persona) else {
            return Ok(());
        };
        let files = self.confinement(root)?;
        let from = folder_of(&running.root);
        let to = files.canonical_root().to_path_buf();
        if to == from {
            return Ok(());
        }
        running.service.move_workspace(&from, &to).await?;
        let mut served = self.running.write().unwrap_or_else(|e| e.into_inner());
        if let Some(running) = served.get_mut(persona) {
            *running.root.write().unwrap_or_else(|e| e.into_inner()) = to;
            running.served.files = files;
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

    /// [`Self::put_in_service`] for every persona served.
    pub(crate) async fn put_all_in_service(
        &self,
        saved: tokio::sync::MutexGuard<'_, ()>,
    ) -> Vec<NotInService> {
        let personas: Vec<Persona> = self.running().keys().cloned().collect();
        self.put_in_service(saved, &personas).await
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
    }

    fn running(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<Persona, Running>> {
        self.running.read().unwrap_or_else(|e| e.into_inner())
    }

    /// `persona`'s service, folder and confinement, while it is served.
    pub(crate) fn running_of(&self, persona: &Persona) -> Option<Running> {
        self.running().get(persona).cloned()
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

    pub(crate) fn served(&self, persona: &Persona) -> Option<Served> {
        self.running().get(persona).map(|r| r.served.clone())
    }

    /// Where `persona`'s file tools may act, while it is served.
    pub(crate) fn files(&self, persona: &Persona) -> Option<Arc<Confinement>> {
        self.served(persona).map(|served| served.files)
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

    /// `persona`'s composition from `roster`, with the host's grants and file confinement.
    pub(crate) fn composition(&self, roster: &Roster, persona: &Persona) -> Arc<HostComposition> {
        let mut host = service_composition(
            roster,
            persona,
            Arc::clone(&self.grants),
            self.served(persona),
        );
        if let Some(definition) = roster.definition(persona).filter(|d| d.only_model) {
            let own = self.model_view(persona, definition).effective;
            // With no model at all, the empty name resolves to none: nothing else reads.
            Arc::make_mut(&mut host).only_model = Some(own.unwrap_or_default());
        }
        host
    }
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

/// A persona's working folder, resolved.
pub(crate) struct OwnFolder {
    pub(crate) path: PathBuf,
    /// The owner pointed it, by the definition's `root` or a link, at a folder outside the one
    /// the assistant keeps its personas' folders in.
    pub(crate) outside: bool,
}

/// The harness source the owner's authenticated words carry. The harness knows no Telegram
/// source; the channel itself is recorded on the stored message, not in the session.
const OWNER_SOURCE: &str = "user:http";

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

/// Sends the owner's `content` to conversation `id`, without waiting for the turn.
pub(crate) async fn say(
    service: &Service,
    id: SessionId,
    content: Vec<ContentBlock>,
) -> Result<(), HostError> {
    submit(service, id, OWNER_SOURCE, content).await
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

/// The folders no persona's file tool may touch: [`AssistantDirs::protected`], and the backups
/// written from the owner's page, which hold the provider keys and every conversation.
fn protected_from_personas(dirs: &AssistantDirs, withnav: &[PathBuf]) -> Vec<PathBuf> {
    let mut protected = dirs.protected(withnav);
    protected.push(crate::backup::page_backups_dir(dirs));
    protected
}

/// The session configuration of `persona`'s service: the assistant's, with
/// `<personas_dir>/<id>` as the home its skill discovery reads `.agents/skills` from.
pub(crate) fn persona_config(dirs: &AssistantDirs, persona: &Persona) -> SessionConfig {
    SessionConfig {
        rules_roots: RulesRoots {
            home: Some(dirs.personas_dir.join(persona.id())),
        },
        ..dirs.session_config()
    }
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
    served: Option<Served>,
) -> Arc<HostComposition> {
    let mut host = (*roster.composition(persona, grants, served)).clone();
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
pub(crate) mod tests {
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
    use crate::shipped_skills::COORDINATOR_SKILLS;
    use crate::shipped_skills::tests::validations;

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

    pub(crate) fn home() -> (tempfile::TempDir, AssistantDirs, Engine) {
        let root = tempfile::tempdir().unwrap();
        let dirs = AssistantDirs::under(&root.path().join("assistant")).unwrap();
        dirs.create().unwrap();
        let engine = Engine::open(dirs.engine_db()).unwrap();
        (root, dirs, engine)
    }

    // Given a fresh home
    // When only the Coordinator is started
    // Then it alone has a service and a conversation database, in its own workspace with its
    //   validated skill, and closing the host drains it
    #[tokio::test]
    async fn starting_the_coordinator_alone_opens_nothing_of_the_other_personas() {
        let (_root, dirs, engine) = home();
        let host = PersonaHost::start_only(&dirs, None, &[Persona::Coordinator], &engine).unwrap();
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
        let host = PersonaHost::start_only(&dirs, None, &[Persona::Coordinator], &engine).unwrap();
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
        let host = PersonaHost::start_only(&dirs, None, &[Persona::Coordinator], &engine).unwrap();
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

    // Given a started host, then the owner's edit of Budget's definition
    // When the host starts again
    // Then Budget's sessions run with the edited contract and tools, the others unchanged
    #[tokio::test]
    async fn an_edited_definition_applies_at_the_next_start() {
        let (_root, dirs, engine) = home();
        let host = PersonaHost::start(&dirs, None, &engine).unwrap();
        let before = host.composition(Persona::Coordinator);
        host.close().await;
        std::fs::write(
            crate::personas::definition_file(&dirs.personas_dir, Persona::Budget),
            "---\ndescription: Counts\ntools:\n  ask: true\n---\nCount twice.\n",
        )
        .unwrap();
        let host = PersonaHost::start(&dirs, None, &engine).unwrap();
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
        assert!(PersonaHost::start_only(&dirs, None, &[Persona::Extraction], &engine,).is_err());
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
            "---\ntools:\n  session_attach: true\n---\nPlan.".to_owned(),
            format!("---\nroot: {}\n---\nPlan.", checkout.join("ops").display()),
        ] {
            std::fs::create_dir_all(&dirs.personas_dir).unwrap();
            std::fs::write(&ops, &text).unwrap();
            let started =
                PersonaHost::start_below(&dirs, None, None, &engine, LIVE, Some(root.path()));
            let Err(HostError::Definition(error)) = started else {
                panic!("{text} was accepted");
            };
            assert_eq!(error.file, ops, "{error}");
        }
        assert!(!dirs.data_dir.join("personas/coordinator.db").exists());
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
