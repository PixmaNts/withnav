//! What a persona's session is given as it opens, fresh, resumed or child: its folder as the only
//! place it writes without the permission decision, and the tools of its persona.

use crate::task_turns::TaskTurns;
use std::sync::Arc;
use withnav_harness::bus::ResumeOutcome;

use bosco_engine::Engine;
use withnav_harness::agent::actor::AgentActor;
use withnav_harness::agent::definitions::AgentAccess;
use withnav_harness::session::{SessionHooks, StartedSession};
use withnav_harness::tools::Tool;

use crate::engine_tools::EngineHooks;
use crate::introspection::HostCell;
use crate::persona_host::{HostCore, LiveRoot, folder_of};
use crate::personas::Persona;

/// The session hook of one persona's service.
pub(crate) struct SessionTools {
    persona: Persona,
    /// Where the gate keeps the doubt on calls that got no answer.
    tasks: Arc<TaskTurns>,
    /// The persona's root, resolved.
    root: LiveRoot,
    /// Every persona's (Bosco's six, the task board's two for another); its grants, read live,
    /// decide what a session is offered, and its access is read when each session starts.
    engine_tools: EngineHooks,
    /// Where the displays and Bosco's own tools find the host.
    host: HostCell,
    /// The engine of the workflows the persona calls, and of the tasks Bosco delegates.
    engine: Engine,
    news: tokio::sync::watch::Sender<()>,
}

impl SessionTools {
    pub(crate) fn of(
        core: &HostCore,
        persona: &Persona,
        root: LiveRoot,
        tasks: Arc<TaskTurns>,
    ) -> Self {
        let (live, reading) = (Arc::clone(&core.live), persona.clone());
        let engine_tools = EngineHooks::for_persona(
            core.engine.clone(),
            persona.clone(),
            Arc::clone(&root),
            Arc::new(move || {
                live.current()
                    .definition(&reading)
                    .map_or(AgentAccess::ReadOnly, |definition| definition.agent.access)
            }),
        );
        Self {
            persona: persona.clone(),
            tasks,
            root,
            engine_tools,
            host: Arc::clone(&core.introspected),
            engine: core.engine.clone(),
            news: core.news.clone(),
        }
    }

    /// The tools Bosco alone holds: reading and proposing what the host is made of, entrusting
    /// work and, where the owner is, writing apps.
    fn install_boscos(&self, session: &StartedSession, actor: &mut AgentActor) {
        let (host, engine) = (&self.host, &self.engine);
        crate::introspection::install(host, session, actor);
        crate::settings_tools::install(host, session, actor);
        crate::connections::install(host, session, actor);
        crate::delegation::install(host, engine, session, actor);
        crate::agent_work::install(host, engine, session, actor);
        crate::scheduled_task_tools::install(host, engine, session, actor);
        crate::note_runs::install(engine, actor);
        let owner = self
            .engine_tools
            .granted(session)
            .contains(&crate::engine_tools::WORKFLOW_PROPOSE);
        // Where the owner is not, nobody answers a question nor a question.
        if owner && let Some(core) = host.get().and_then(std::sync::Weak::upgrade) {
            let conversation = session.id.to_string();
            crate::apps::install(&core.apps, &conversation, actor);
        }
    }
}

impl std::fmt::Debug for SessionTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionTools")
            .field("persona", &self.persona)
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl SessionHooks for SessionTools {
    fn configure_actor(&self, _editor: bool, _actor: &mut AgentActor) {}

    /// Telegram is told of each new thing in a conversation, and the call ids the gate noted for
    /// a root session are dropped when it ends. A child session is configured and gated under its
    /// own id, and a call takes its noted id at once, so a child leaves nothing behind.
    fn started(
        &self,
        info: StartedSession,
        _sender: withnav_harness::session::SessionSender,
        subscription: withnav_harness::session::Subscription,
        cancel: tokio_util::sync::CancellationToken,
    ) {
        if info.resumed
            && let ResumeOutcome::Replay(events) = &subscription.replay
        {
            self.tasks.recall(&info.id.to_string(), events);
        }
        if let Some(mut live) = subscription.live {
            let news = self.news.clone();
            tokio::spawn(async move {
                while let Some(event) = live.recv().await {
                    if event.kind != "llm.delta" {
                        news.send_replace(());
                    }
                }
            });
        }
        let session = info.id.to_string();
        tokio::spawn(async move {
            cancel.cancelled().await;
            crate::workflow_tools::forget_session(&session);
        });
    }

    /// The harness's scratch folders and the system temporary folders, where a native write would
    /// run without the permission flow, are taken away: a write anywhere else than the persona's
    /// folder goes through the full decision.
    fn configure_session_actor(&self, session: &StartedSession, actor: &mut AgentActor) {
        actor.tool_context.writable_roots = vec![folder_of(&self.root)];
        actor.scratch_roots.clear();
        actor.permission_dirs.temp.clear();
        self.engine_tools.configure_session_actor(session, actor);
        crate::workflow_tools::install(&self.engine, &self.persona, session, actor);
        crate::displays::tool::install(&self.host, &self.persona, session, actor);
        if self.persona.is_bosco() {
            self.install_boscos(session, actor);
        }
        crate::secret_requests::install(actor);
        // Only a registry that already holds bash (granted, not read-only) gets it, under the
        // same name.
        if actor.registry.get("bash").is_some() {
            actor.registry.register(persona_bash());
        }
    }
}

/// The `bash` of a persona, in its conversations and in an approved workflow's agent step: a
/// command gets the host's path, home, temporary folder and locale, never the rest of its
/// environment, where Bosco's own credentials are.
pub(crate) fn persona_bash() -> Box<dyn Tool> {
    Box::new(withnav_harness::tools::bash::BashWithEnv::new(
        withnav_harness::mcp::config::base_env(),
    ))
}
