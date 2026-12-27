//! The engine's personas port over the running persona services: whether one is served now,
//! and one tool-free turn of it ([`crate::persona_host::PersonaHost::one_shot`]) for a
//! workflow's `agent` step.
//!
//! The port holds the host weakly, as the tools port does: once the host is gone no persona is
//! served and every turn is unavailable.

use std::sync::{Arc, Weak};

use assistant_core::extension::ModelNow;
use assistant_engine::ports::agents::{
    AgentFailure, AgentFuture, AgentRequest, BoundedAgentRequest, PersonaAgents,
};
use tokio_util::sync::CancellationToken;
use withnav_harness::session::OneShotError;

use crate::off_conversation::OneShotLimits;
use crate::persona_host::{HostCore, PersonaHost};

/// The port the host gives the engine ([`assistant_engine::Engine::set_agents`]).
pub(crate) struct HostAgents {
    core: Weak<HostCore>,
}

impl HostAgents {
    pub(crate) fn new(core: &Arc<HostCore>) -> Arc<Self> {
        Arc::new(Self {
            core: Arc::downgrade(core),
        })
    }
}

/// What the engine records of a turn without an answer: never model or provider text.
fn failure(error: OneShotError) -> AgentFailure {
    match error {
        OneShotError::Unprepared | OneShotError::Provider => AgentFailure::Unavailable,
        OneShotError::ShuttingDown | OneShotError::Cancelled => AgentFailure::Cancelled,
        OneShotError::TooLarge => {
            AgentFailure::Rejected("the request does not fit the model's input budget")
        }
        OneShotError::TimedOut => AgentFailure::TimedOut,
        OneShotError::NoStep => {
            AgentFailure::Rejected("the configured step limit allows no model step")
        }
        OneShotError::ToolCall => {
            AgentFailure::Rejected("the persona asked for a tool; the step holds none")
        }
        OneShotError::Incomplete => AgentFailure::Rejected("the answer did not finish"),
        OneShotError::Blank => AgentFailure::Rejected("the answer is blank"),
        OneShotError::TooLong => AgentFailure::Rejected("the answer is longer than allowed"),
        OneShotError::OutputLimit => AgentFailure::OutputLimit,
        OneShotError::TurnLimitReached => {
            AgentFailure::Rejected("the model request limit was reached without a final answer")
        }
        OneShotError::CallNotRecorded => {
            AgentFailure::Rejected("the tool call could not be recorded")
        }
    }
}

impl PersonaAgents for HostAgents {
    fn serves(&self, persona: &str) -> bool {
        self.core.upgrade().is_some_and(|core| core.serves(persona))
    }

    fn only_model(&self, persona: &str) -> Option<String> {
        let core = self.core.upgrade()?;
        let persona = core.live.current().persona(persona)?.clone();
        core.composition(&core.live.current(), &persona)
            .only_model
            .clone()
    }

    fn model_name(&self, persona: &str) -> Option<String> {
        let core = self.core.upgrade()?;
        let persona = core.live.current().persona(persona)?.clone();
        crate::introspection::model_of(&core, &persona)
    }

    fn model(&self, persona: &str) -> Option<ModelNow> {
        let core = self.core.upgrade()?;
        let persona = core.live.current().persona(persona)?.clone();
        let alias = crate::introspection::model_of(&core, &persona)?;
        let only = self.only_model(persona.id()).is_some();
        let resolved = withnav_harness::provider::config::load_models(
            Some(&core.dirs.models_path()),
            &core.root(&persona)?,
            &core.dirs.config_dir,
        )
        .ok()
        .and_then(|(catalog, _)| catalog.resolve(&alias).ok());
        Some(match resolved {
            Some(resolved) => ModelNow {
                model: resolved.model.model,
                provider: Some(resolved.provider_name),
                only,
            },
            None => ModelNow {
                model: alias,
                provider: None,
                only,
            },
        })
    }

    fn run_bounded(&self, request: BoundedAgentRequest) -> AgentFuture<'_> {
        Box::pin(async move {
            let core = self.core.upgrade().ok_or(AgentFailure::Unavailable)?;
            let cancel = CancellationToken::new();
            let _guard = cancel.clone().drop_guard();
            PersonaHost::from_core(core)
                .bounded_turn(request, &cancel)
                .await
                .map_err(|error| match error {
                    OneShotError::TurnLimitReached => AgentFailure::TurnLimitReached,
                    OneShotError::Blank | OneShotError::TooLong => AgentFailure::AnswerOutOfBounds,
                    OneShotError::CallNotRecorded => AgentFailure::Cancelled,
                    _ => failure(error),
                })
        })
    }

    fn run(&self, request: AgentRequest) -> AgentFuture<'_> {
        Box::pin(async move {
            let core = self.core.upgrade().ok_or(AgentFailure::Unavailable)?;
            let persona = core
                .live
                .current()
                .persona(&request.persona)
                .cloned()
                .ok_or(AgentFailure::Unavailable)?;
            let limits = OneShotLimits {
                max_output_tokens: request.max_output_tokens,
                max_answer_bytes: request.max_answer_bytes,
                deadline: request.timeout,
            };
            PersonaHost::from_core(core)
                .one_shot(
                    &persona,
                    &request.goal,
                    &request.data,
                    limits,
                    &CancellationToken::new(),
                )
                .await
                .map_err(failure)
        })
    }
}
