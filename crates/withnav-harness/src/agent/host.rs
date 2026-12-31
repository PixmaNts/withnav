//! What a host product composes its sessions from: the contract every turn request starts with,
//! the ceiling on the tools a session may hold, the agent roster, whether the workspace's local
//! instructions are read, the flow profile its sessions' flows run with, and the instructions of
//! the compaction summary request.
//!
//! WithNav's composition ([`HostComposition::withnav`]) keeps every existing choice: the coding
//! contract, no tool ceiling, agents discovered from the built-ins and the agent folders,
//! `AGENTS.md`/`CLAUDE.md`/`rules.md` discovery, WithNav's flow catalogue, built-ins and intent
//! input, and the coding agent's summary instructions. Another host on the same turn loop passes its
//! own. The ceiling is enforced where a tool is advertised and where it is dispatched
//! ([`crate::agent::actor::AgentActor::tool_allowed_for_role`]), so a tool that reaches the
//! registry later (an MCP refresh, a hook, the skills snapshot) is still neither offered to the
//! model nor run.
//!
//! A host may also pass a [`ToolGate`]: a policy consulted immediately before each action an
//! outside observer could notice (a dispatch, a skill read, a yield to a human, a question, a
//! saved rule), whatever decided the call, yolo included. It only narrows: a refusal becomes the
//! call's tool error and nothing runs. WithNav passes none, and its sessions behave exactly as
//! they do without the seam.

use crate::bus::event::EventEnvelope;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use super::compaction::SUMMARY_PROMPT;
use super::definitions::Agents;
use super::prompt::SYSTEM_CONTRACT;
use crate::flows::profile::FlowProfile;

/// Which registry tools a host's sessions may hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCeiling {
    /// Every tool the session assembles: WithNav's behaviour.
    Unbounded,
    /// Only these names; any other tool is absent from requests and refused at dispatch.
    Only(BTreeSet<String>),
    /// [`Self::Only`]'s names, plus every tool of these MCP server ids (wire names
    /// `mcp__<id>__…`): for servers the host starts without knowing their tools in advance.
    /// Server ids never contain `__`, so one id's prefix never covers another id's tools.
    OnlyWithServers {
        names: BTreeSet<String>,
        mcp_servers: BTreeSet<String>,
    },
}

impl ToolCeiling {
    pub fn only<I, S>(names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::Only(names.into_iter().map(Into::into).collect())
    }

    pub fn permits(&self, name: &str) -> bool {
        match self {
            Self::Unbounded => true,
            Self::Only(names) => names.contains(name),
            Self::OnlyWithServers { names, mcp_servers } => {
                names.contains(name)
                    || name
                        .strip_prefix("mcp__")
                        .and_then(|rest| rest.split_once("__"))
                        .is_some_and(|(server, tool)| {
                            !tool.is_empty() && mcp_servers.contains(server)
                        })
            }
        }
    }
}

/// Where a [`ToolGate`] is consulted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatePoint {
    /// Before a tool is offered to the model, in a request or the live offer list: a refusal
    /// hides it from both. The call-time points still judge every action.
    Offer,
    /// Before the permission decision runs: no question is asked, no decision recorded, no
    /// skill validated or loaded for a call refused here.
    Admission,
    /// Immediately before the registry runs the call, on every path into it.
    Dispatch,
    /// Before a skill's content is read, for the model's `skill` call and the Captain's
    /// selection alike.
    SkillLookup,
    /// Before the turn yields to a human for an `ask` or a `request_secret`.
    Yield,
    /// Before the rules of an "Always" answer are saved.
    SaveRule,
}

/// What a host that lets every call run but the dangerous ones says about one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Guarded {
    /// Someone is there to answer a question.
    pub attended: bool,
    /// The tool is the host's own, not a server's whose calls may change something.
    pub own_tool: bool,
}

/// What a [`ToolGate`] is asked about. The session and agent come from the harness, never from
/// the model's arguments.
#[derive(Debug, Clone, Copy)]
pub struct GateQuery<'a> {
    pub session: &'a str,
    pub agent: Option<&'a str>,
    pub point: GatePoint,
    /// The provider's call id; `None` for a Captain's skill selection, which has no call yet.
    pub call_id: Option<&'a str>,
    pub tool: &'a str,
    /// The tool says that its calls change nothing ([`crate::tools::Tool::only_reads`]); false
    /// while there is no call yet.
    pub only_reads: bool,
    pub args: &'a serde_json::Value,
    /// The canonical target a file tool (`read`, `write`, `edit`) or a search (`grep`, `glob`)
    /// is bound to before its decision: the same at [`GatePoint::Admission`],
    /// [`GatePoint::SaveRule`] and [`GatePoint::Dispatch`], and the one its question names and
    /// its approval runs on; a call whose path resolves to another file by then is refused.
    /// `None` for any other tool, at the other points, and for a path with no single identity
    /// (unresolvable, a directory for `read`/`write`/`edit`, or through a dangling link).
    pub target: Option<&'a Path>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GateVerdict {
    Run,
    /// Refused; the reason is what the model reads.
    Refuse(String),
}

/// Why the permission decision did not let a call run, for a host that words it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefusedBy {
    /// A rule the Captain wrote, as `action resource`.
    Rule(String),
    /// A catastrophe, never run; says what was recognised.
    Catastrophe(String),
    /// A call that needs the owner's answer, and why.
    Needs(String),
    /// The fixed floor: a credential.
    Credential,
    /// The fixed floor: a path that cannot be resolved, or the product's own files.
    Floor,
    /// The same call several times in a row.
    Loop,
    /// The permission flow, with what it found; empty when it gave no detail.
    Judgement(Vec<Finding>),
    /// No decision model judged the call: none is set, or it failed.
    NoJudge,
    /// The Captain's written rules could not be read.
    UnreadableRules,
}

/// The request a session's permission flows judge its calls against, when the host knows it
/// better than the transcript does: a turn whose messages another agent or a task wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuppliedRequest {
    /// The Captain's own words, or a text he read and started.
    pub captain: String,
    /// What an agent made of them: context that identifies the work, never authority.
    pub wording: Option<String>,
}

/// One thing the built-in permission flow found against a call. No score nor threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Finding {
    Credential,
    ExternalEffect,
    NotRecoverable,
    BeyondRequest,
}

/// A call the decision did not let run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The decision would ask a human; false when it denies outright.
    pub asks: bool,
    pub by: RefusedBy,
}

/// A host's policy on the actions of its sessions. Children share their root's composition, so
/// one gate instance answers for a whole conversation tree. An implementation fails closed: an
/// error, an unknown session or an unavailable source is a [`GateVerdict::Refuse`].
pub trait ToolGate: Send + Sync + std::fmt::Debug {
    /// Whether the decision lets `session`'s calls of `tool` run unless they are dangerous or a
    /// written rule says otherwise; `None`, the default, decides every call as WithNav does.
    fn guards(&self, _session: &str, _tool: &str) -> Option<Guarded> {
        None
    }

    fn check(&self, query: &GateQuery<'_>) -> GateVerdict;

    /// The text the model reads for a call the permission decision did not let run. For a
    /// refusal that [`Refusal::asks`], `Some` also raises no question: the call is refused and
    /// the turn goes on, for a session where nobody can answer. `None` keeps the harness's own
    /// behaviour.
    fn refused(
        &self,
        _session: &str,
        _tool: &str,
        _args: &serde_json::Value,
        _refusal: &Refusal,
    ) -> Option<String> {
        None
    }

    /// What a call of `tool` will do, in a sentence for the question that asks to allow it.
    fn summary(&self, _tool: &str) -> Option<String> {
        None
    }

    /// The request of `session`'s turn; `None` leaves what the transcript says.
    fn request(&self, _session: &str) -> Option<SuppliedRequest> {
        None
    }

    /// Whether the host has ended `session`'s turn: the model is asked one last time, offered
    /// no tool, and nothing it calls in that answer runs.
    fn closed(&self, _session: &str) -> bool {
        false
    }

    /// How long to wait before a call left without an answer
    /// ([`crate::tools::ToolResult::unanswered`]) leaves again by itself, having left `sent` times;
    /// `None`: it does not, and the model reads that no answer came.
    fn leaves_again(&self, _only_reads: bool, _sent: u32) -> Option<std::time::Duration> {
        None
    }

    /// What the model reads after the words of a call that got no answer and does not leave
    /// again; `None` leaves the tool's words alone.
    fn unanswered_note(&self, _tool: &str, _only_reads: bool) -> Option<&'static str> {
        None
    }

    /// Why this very call is the Captain's to allow whatever allows it, because it may already
    /// have been made: the question's reason. `None`: the decision stands.
    fn doubt(
        &self,
        _session: &str,
        _tool: &str,
        _only_reads: bool,
        _args: &serde_json::Value,
    ) -> Option<String> {
        None
    }

    /// The stored events of the resumed conversation `session` and of its subagents, oldest
    /// first: the host reads back what a stop of the process made it forget.
    fn recall(&self, _session: &str, _events: &[EventEnvelope]) {}

    /// What a call a subagent made came to, told to the conversation `caller` that started it: a
    /// call left without an answer is its doubt too.
    fn helper_finished(
        &self,
        _caller: &str,
        _tool: &str,
        _args: &serde_json::Value,
        _result: &crate::tools::ToolResult,
    ) {
    }

    /// Observes a tool result before the runtime publishes it. A result can
    /// represent a refusal or cancellation, not necessarily a dispatched call.
    fn tool_finished(&self, _session: &str, _call_id: &str, _result: &crate::tools::ToolResult) {}

    /// Whether `tool` may be offered in this session, before a call exists. The default asks
    /// [`Self::check`] at the offer point; a host may narrow it to the session rule its
    /// call-time check shares, without the argument or grant checks.
    fn offers(&self, query: &GateQuery<'_>) -> bool {
        self.check(query) == GateVerdict::Run
    }
}

/// A sessionless caller's record of admitted work, awaited on both sides of dispatch.
pub trait BoundedCallObserver: Send + Sync {
    /// Asked before each request to the model; false stops the turn there.
    fn may_ask(&self) -> CallRecord<'_> {
        Box::pin(std::future::ready(true))
    }

    /// How many times a final answer the host cannot take may be asked again.
    fn answer_retries(&self) -> usize {
        0
    }

    /// Why the host cannot take `answer`, in words for the model.
    fn answer_fault(&self, _answer: &str) -> Option<String> {
        None
    }

    /// `only_reads` is what the tool says of itself ([`crate::tools::Tool::only_reads`]).
    fn dispatched<'a>(&'a self, id: &'a str, tool: &'a str, only_reads: bool) -> CallRecord<'a>;
    fn settled<'a>(
        &'a self,
        id: &'a str,
        tool: &'a str,
        result: &'a crate::tools::ToolResult,
    ) -> CallRecord<'a>;
}

pub type CallRecord<'a> = std::pin::Pin<Box<dyn Future<Output = bool> + Send + 'a>>;

/// A host's session composition. Cheap to share behind an `Arc`.
#[derive(Debug, Clone)]
pub struct HostComposition {
    /// The first system message of every turn request.
    pub contract: Arc<str>,
    pub tools: ToolCeiling,
    /// The agents a session may run as. `None` discovers them (built-ins, then the OpenCode,
    /// user and project agent folders); `Some` is the whole roster, nothing is read from disk.
    pub agents: Option<Arc<Agents>>,
    /// Whether the workspace's local instruction files join the request.
    pub local_instructions: bool,
    /// The catalogue, built-ins and workspace inputs of the sessions' flows.
    pub flows: Arc<FlowProfile>,
    /// What the model writing a compaction summary is told it is doing.
    pub summary_prompt: Arc<str>,
    /// Whether the model is told in a message when the tools of its conversation change.
    pub tool_change_note: bool,
    /// The one model that may read the sessions' conversations; `None` is WithNav's: each layer
    /// reads with its own. With one, summaries, the permission review and the goal check use it,
    /// the work of a decision model (pruning, permission flows, watchdogs) is not run, and a
    /// model that cannot be used is never replaced by another. Without the flows' judgement the
    /// written rules decide, and there is nothing left for a review to read.
    pub only_model: Option<String>,
    /// The host's policy on every action; `None` is WithNav's: no check at all.
    pub gate: Option<Arc<dyn ToolGate>>,
    /// Whether the sessions' questions are kept for the owner: a written message then ignores a
    /// permission or secret request, and the model reads that it got no answer. WithNav's `false`
    /// cancels the request, and takes the text as the answer to a secret request.
    pub keeps_questions: bool,
}

static WITHNAV: LazyLock<Arc<HostComposition>> = LazyLock::new(|| {
    Arc::new(HostComposition {
        contract: Arc::from(SYSTEM_CONTRACT),
        tools: ToolCeiling::Unbounded,
        agents: None,
        local_instructions: true,
        flows: FlowProfile::withnav(),
        summary_prompt: Arc::from(SUMMARY_PROMPT),
        tool_change_note: false,
        only_model: None,
        gate: None,
        keeps_questions: false,
    })
});

impl HostComposition {
    /// WithNav's composition, shared.
    pub fn withnav() -> Arc<Self> {
        Arc::clone(&WITHNAV)
    }

    pub fn permits(&self, tool: &str) -> bool {
        self.tools.permits(tool)
    }

    /// Whether the host's gate offers `query.tool` in `query.session`; true with no gate.
    pub fn offers(&self, query: &GateQuery<'_>) -> bool {
        self.gate.as_ref().is_none_or(|gate| gate.offers(query))
    }

    /// The gate's refusal of `query`, worded for the model; `None` when it may run or when the
    /// host has no gate.
    pub fn refusal(&self, query: &GateQuery<'_>) -> Option<String> {
        match self.gate.as_ref()?.check(query) {
            GateVerdict::Run => None,
            GateVerdict::Refuse(reason) => Some(format!(
                "tool '{}' is refused by this session's host policy: {reason}",
                query.tool
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withnav_keeps_the_coding_contract_and_every_tool() {
        let host = HostComposition::withnav();
        assert_eq!(&*host.contract, SYSTEM_CONTRACT);
        assert_eq!(host.tools, ToolCeiling::Unbounded);
        assert!(host.agents.is_none());
        assert!(host.local_instructions);
        assert!(Arc::ptr_eq(&host.flows, &FlowProfile::withnav()));
        assert_eq!(&*host.summary_prompt, SUMMARY_PROMPT);
        assert!(host.gate.is_none());
        assert!(host.only_model.is_none());
        for tool in ["read", "write", "edit", "bash", "mcp__x__y", "anything"] {
            assert!(host.permits(tool));
        }
    }

    #[test]
    fn an_explicit_ceiling_permits_only_its_names() {
        let ceiling = ToolCeiling::only(["ask"]);
        assert!(ceiling.permits("ask"));
        for tool in [
            "read", "write", "edit", "bash", "grep", "glob", "fetch", "skill", "task",
        ] {
            assert!(!ceiling.permits(tool), "{tool}");
        }
    }

    #[test]
    fn a_server_ceiling_permits_its_names_and_only_the_named_servers_tools() {
        let ceiling = ToolCeiling::OnlyWithServers {
            names: ["ask".to_owned(), "mcp__poc__state".to_owned()].into(),
            mcp_servers: ["files".to_owned()].into(),
        };
        for tool in [
            "ask",
            "mcp__poc__state",
            "mcp__files__read",
            "mcp__files__a__b",
        ] {
            assert!(ceiling.permits(tool), "{tool}");
        }
        for tool in [
            "read",
            "mcp__poc__mail_read",
            "mcp__files__",
            "mcp__files_x__read",
            "mcp__file__read",
            "files__read",
            "mcp__other__read",
        ] {
            assert!(!ceiling.permits(tool), "{tool}");
        }
    }
}
