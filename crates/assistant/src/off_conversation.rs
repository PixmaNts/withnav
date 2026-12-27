//! What a served persona does outside any conversation: one tool call, one answer without tools
//! or by the tools given, and an approved workflow's agent step. Each runs through the persona's
//! own service, so under its contract, tool ceiling, folder and live grants; nothing is stored in
//! its conversations.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use assistant_core::definitions::validator::AGENT_MCP_TOOL_PREFIX;
use assistant_engine::ports::agents::{AgentCallObserver, AgentCallOutcome, BoundedAgentRequest};
use tokio_util::sync::CancellationToken;
use withnav_harness::agent::host::{BoundedCallObserver, CallRecord, HostComposition};
use withnav_harness::session::{
    AloneCall, BoundedTurn, Consent, OneShotError, OneShotTurn, UnattendedRefusal,
};
use withnav_harness::tools::{Tool, ToolStatus};

use crate::grants::{Confinement, WorkflowGate};
use crate::persona_host::{PersonaHost, folder_of, service_composition};
use crate::personas::{Persona, Roster};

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

impl PersonaHost {
    /// Calls `tool`, granted to `persona`, once with `arguments`, outside any conversation, for
    /// `requester` (a workflow run): through `persona`'s own service, its admitted servers, its
    /// current tool ceiling and live grants, and the permission rules of its root and agent, with
    /// what `consent` says the caller's frame holds ([`withnav_harness::session::Service::call_alone`]).
    /// `Err` means nothing was sent; a persona this host does not serve has no tool to call.
    pub async fn call_mcp_tool(
        &self,
        persona: &Persona,
        requester: &str,
        tool: GrantedMcpTool<'_>,
        arguments: serde_json::Map<String, serde_json::Value>,
        cancel: &CancellationToken,
        consent: Consent,
    ) -> Result<withnav_harness::mcp::DirectOutcome, UnattendedRefusal> {
        let Some(running) = self.core().running_of(persona) else {
            return Err(UnattendedRefusal::NotAdmitted);
        };
        // The service's gate reads grants by wire name, which two (server, tool) pairs can
        // share; the pair itself must be granted now, by the definitions in effect.
        let exact = self
            .roster()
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
        let arguments = serde_json::Value::Object(arguments);
        let call = AloneCall {
            workspace: &folder_of(&running.root),
            agent: persona.id(),
            requester,
            tool: tool.wire,
            args: &arguments,
            target: None,
        };
        let named = (tool.server, tool.tool);
        running
            .service
            .call_alone(call, named, consent, cancel)
            .await
    }

    /// One turn of `persona` outside any conversation: its own service, agent, model and
    /// contract, the approved `goal`, and `data` (values the caller projected) sent as data,
    /// not as the owner's words. The turn holds no tool, reads no history, local instructions or
    /// skill, is never stored, and returns only a finished answer within `limits`
    /// ([`withnav_harness::session::Service::one_shot_turn`]). A persona this host does not serve
    /// is [`OneShotError::Unprepared`].
    pub async fn one_shot(
        &self,
        persona: &Persona,
        goal: &str,
        data: &str,
        limits: OneShotLimits,
        cancel: &CancellationToken,
    ) -> Result<String, OneShotError> {
        let core = self.core();
        let running = core.running_of(persona).ok_or(OneShotError::Unprepared)?;
        let turn = OneShotTurn {
            workspace: &folder_of(&running.root),
            agent: persona.id(),
            model: core.model.as_deref(),
            host: service_composition(
                &self.roster(),
                persona,
                Arc::clone(&core.grants),
                Some(running.served),
            ),
            goal,
            data,
            max_output_tokens: limits.max_output_tokens,
            max_answer_bytes: limits.max_answer_bytes,
            deadline: limits.deadline,
        };
        running.service.one_shot_turn(turn, cancel).await
    }

    /// One turn of `persona` outside any conversation, in which it holds `tools` alone, for at
    /// most `steps` requests: [`Self::one_shot`] for an answer the model gives by a tool.
    pub(crate) async fn answer_with(
        &self,
        persona: &Persona,
        goal: &str,
        data: &str,
        (tools, steps): (Vec<Box<dyn Tool>>, usize),
        limits: OneShotLimits,
        cancel: &CancellationToken,
    ) -> Result<String, OneShotError> {
        let core = self.core();
        let running = core.running_of(persona).ok_or(OneShotError::Unprepared)?;
        let turn = BoundedTurn {
            turn: OneShotTurn {
                workspace: &folder_of(&running.root),
                agent: persona.id(),
                model: core.model.as_deref(),
                host: self.gated(&self.roster(), persona, running.served.files),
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
        running.service.bounded_turn(turn, cancel).await
    }

    /// Runs an approved workflow step without starting a persona conversation.
    pub async fn bounded_turn(
        &self,
        request: BoundedAgentRequest,
        cancel: &CancellationToken,
    ) -> Result<String, OneShotError> {
        let roster = self.roster();
        let persona = roster
            .persona(&request.turn.persona)
            .ok_or(OneShotError::Unprepared)?;
        let core = self.core();
        let running = core.running_of(persona).ok_or(OneShotError::Unprepared)?;
        let root: PathBuf = folder_of(&running.root);
        let host = self.gated(&roster, persona, running.served.files);
        let unknown = Arc::new(AtomicBool::new(false));
        let run = async {
            let tools = self.step_tools(persona, &request, &unknown).await?;
            let observer = WorkflowObserver(request.observer.as_ref(), &unknown);
            let turn = BoundedTurn {
                turn: OneShotTurn {
                    workspace: &root,
                    agent: persona.id(),
                    model: core.model.as_deref(),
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
            };
            running.service.bounded_turn(turn, cancel).await
        };
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(OneShotError::Cancelled),
            result = tokio::time::timeout(request.turn.timeout, run) => result.unwrap_or(Err(OneShotError::TimedOut)),
        }
    }

    /// The composition of a turn that holds tools with nobody there: the workflow gate over the
    /// persona's folder.
    fn gated(
        &self,
        roster: &Roster,
        persona: &Persona,
        files: Arc<Confinement>,
    ) -> Arc<HostComposition> {
        let grants = Arc::clone(&self.core().grants);
        let mut host = service_composition(roster, persona, grants, None);
        Arc::make_mut(&mut host).gate = Some(Arc::new(WorkflowGate(files)));
        host
    }

    /// The tools an agent step brings beside the harness's own; `unknown` is raised by one whose
    /// call may have been done with no usable answer.
    async fn step_tools(
        &self,
        persona: &Persona,
        request: &BoundedAgentRequest,
        unknown: &Arc<AtomicBool>,
    ) -> Result<Vec<Box<dyn Tool>>, OneShotError> {
        let core = self.core();
        let mut tools = crate::workflow_tools::bounded_tools(
            &core.engine,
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
                    core,
                    persona,
                    &request.run_id,
                    server,
                    name,
                    unknown,
                )
                .await,
            );
        }
        if request.tools.iter().any(|tool| tool == "fetch") {
            // Takes the place of the harness's own, which trusts a decision nobody made here.
            tools.push(crate::persona_tools::agent_step_fetch(
                core,
                persona,
                &request.run_id,
            ));
        }
        if request.tools.iter().any(|tool| tool == "bash") {
            // Takes the place of the harness's own, which hands a command this whole process's
            // environment.
            tools.push(crate::session_tools::persona_bash());
        }
        Ok(tools)
    }
}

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
