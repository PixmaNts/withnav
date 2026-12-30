//! The host's personas as a workflow's `agent` step uses them: whether one is served now, and
//! one tool-free turn of it outside any conversation.
//!
//! The turn holds no tool and reads nothing but its goal and the data the step projected: it
//! has no effect outside the model call, so a turn cut off before its answer is committed is
//! simply run again; a committed answer is never asked for again.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

/// One turn of `persona`: its approved `goal` and the step's projected `data` (a JSON object).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentRequest {
    pub persona: String,
    pub goal: String,
    pub data: String,
    pub max_output_tokens: u64,
    pub max_answer_bytes: usize,
    /// For the whole turn, its preparation included.
    pub timeout: Duration,
}

/// A sessionless workflow step whose approved tool list is its capability grant.
pub struct BoundedAgentRequest {
    pub turn: AgentRequest,
    pub run_id: String,
    pub step_id: String,
    pub tools: Vec<String>,
    pub max_turns: usize,
    pub observer: std::sync::Arc<dyn AgentCallObserver>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentCallOutcome {
    Ok,
    Error,
    Denied,
    Interrupted,
    /// It was sent and no usable answer came: the turn goes on.
    Unknown,
}

pub type CallRecord<'a> = Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

/// Records each call under the run claim. A false result stops the turn.
pub trait AgentCallObserver: Send + Sync {
    /// Asked before each request to the model: false once the run lost its claim, was cancelled
    /// or its persona paused, and the turn stops there.
    fn may_ask(&self) -> CallRecord<'_> {
        Box::pin(std::future::ready(true))
    }

    /// How many times an answer that is not the step's declared result may be asked again.
    fn answer_retries(&self) -> usize {
        0
    }

    /// Why `answer` is not the declared result, in words for the model.
    fn answer_fault(&self, _answer: &str) -> Option<String> {
        None
    }

    /// Sequence of the acknowledged dispatch, if this observer assigns one.
    fn sequence(&self) -> Option<i64> {
        None
    }
    /// `only_reads` is what the tool says of itself: a turn cut during such a call may run again.
    fn dispatched<'a>(&'a self, id: &'a str, tool: &'a str, only_reads: bool) -> CallRecord<'a>;
    fn settled<'a>(
        &'a self,
        id: &'a str,
        tool: &'a str,
        outcome: AgentCallOutcome,
    ) -> CallRecord<'a>;
}

/// Why a turn gave no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentFailure {
    /// The persona, its model or its provider cannot be reached now.
    Unavailable,
    /// The turn was cut off: no answer, and nothing done.
    Cancelled,
    /// The turn did not finish before its deadline.
    TimedOut,
    TurnLimitReached,
    AnswerOutOfBounds,
    OutputLimit,
    /// The turn ran and gave no usable answer: a tool call, an unfinished, blank or over-long
    /// answer, or a request over the model's input budget.
    Rejected(&'static str),
}

pub type AgentFuture<'a> = Pin<Box<dyn Future<Output = Result<String, AgentFailure>> + Send + 'a>>;

/// The host's personas.
pub trait PersonaAgents: Send + Sync {
    /// Whether the host serves `persona` now.
    fn serves(&self, persona: &str) -> bool;

    /// The one model that may read what `persona` reads, when its owner restricted it.
    fn only_model(&self, _persona: &str) -> Option<String> {
        None
    }

    /// Who reads what `persona` is handed by a restricted one: the model it keeps to, or words
    /// saying it keeps to none, which equal no model.
    fn kept_to(&self, persona: &str) -> Option<String> {
        self.only_model(persona).or_else(|| {
            let theirs = self.model_name(persona)?;
            Some(format!(
                "{theirs} (activez « N’utiliser que ce modèle » sur « {persona} »)"
            ))
        })
    }

    /// The catalogue name of the model `persona` answers with now.
    fn model_name(&self, _persona: &str) -> Option<String> {
        None
    }

    /// The model `persona` answers with now, for what the owner reads.
    fn model(&self, _persona: &str) -> Option<bosco_core::app::ModelNow> {
        None
    }

    /// Runs one turn; the answer is finished, not blank and within the request's bounds.
    fn run(&self, request: AgentRequest) -> AgentFuture<'_>;

    fn run_bounded(&self, _request: BoundedAgentRequest) -> AgentFuture<'_> {
        Box::pin(async { Err(AgentFailure::Unavailable) })
    }
}
