//! Bosco drives an outside agent over the Agent Client Protocol, version 1: one process, one
//! session, one prompt, then the agent and its children are stopped. Nothing is ever retried,
//! since an agent that was asked once may already have done the work.
//!
//! Everything the agent says is untrusted data, bounded here; the values of the declared
//! environment are redacted from it. No file or terminal capability is offered.

mod calls;
mod link;
mod mode;
mod session;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use link::Link;
use mode::is_bypass;
use session::{Failure, Session};
use withnav_harness::mcp::{redact, redact_cut};

/// Longest the agent may take to start, open a session and take its mode.
pub const STARTUP: Duration = Duration::from_secs(30);

/// Why a start that outlasts [`Agent::startup`] fails.
pub const TOO_SLOW: &str = "l’agent a mis trop de temps à démarrer";

/// How an agent is started.
pub struct Agent {
    /// Program and arguments, never given to a shell.
    pub argv: Vec<String>,
    /// Absolute. The process also starts in it when it exists on this machine (the folder of an
    /// agent reached over SSH does not).
    pub cwd: PathBuf,
    /// Added to the reduced environment an MCP server gets.
    pub env: BTreeMap<String, String>,
    pub startup: Duration,
    /// Further strings to redact from what the agent says, such as the secret inside a
    /// declared `Bearer …` value.
    pub redact: Vec<String>,
}

/// The mode wanted for the session.
pub enum Mode {
    /// Ask for nothing, when the agent offers it.
    Bypass,
    /// A mode id the agent announces (see [`Probe::modes`]).
    Named(String),
    /// Whatever the agent starts in.
    Own,
}

pub struct Work {
    pub prompt: String,
    pub mode: Mode,
    /// Working time allowed after the prompt is sent; a wait for a permission does not count.
    pub deadline: Duration,
    pub cancel: CancellationToken,
}

/// A question of the agent, for the Captain or a rule to answer.
#[derive(Debug, Clone)]
pub struct PermissionRequest {
    /// The tool call as the agent shows it.
    pub call: Value,
    pub options: Vec<PermissionOption>,
    /// The call is not shown whole (something was too big to keep, or only its id is known):
    /// approval of it must not be offered.
    pub incomplete: bool,
    /// A declared secret was hidden in `call`: what runs is not quite what is shown.
    pub masked: bool,
    /// Cancelled when the agent changes what the call does while the question waits: it is
    /// then refused, whatever is answered.
    pub changed: CancellationToken,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    /// `allow_once`, `allow_always`, `reject_once` or `reject_always`.
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Finished,
    Refused,
    /// `confirmed`: the agent ended the turn itself. Otherwise it was only killed here, and what
    /// it started elsewhere (over SSH) may go on.
    Cancelled {
        confirmed: bool,
    },
    TimedOut {
        confirmed: bool,
    },
    /// The prompt was sent and its fate is not known.
    Unknown {
        why: String,
    },
    /// The prompt was never sent: no work was done.
    NotStarted {
        why: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolUse {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub status: String,
}

#[derive(Debug, Clone)]
pub struct Outcome {
    pub end: End,
    pub answer: String,
    pub tools: Vec<ToolUse>,
    /// The answer or the list of tools was cut, here or by the agent's own limits.
    pub truncated: bool,
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    /// The mode in effect, as last told by the agent.
    pub mode: Option<String>,
    /// Why the wanted mode is not the one in effect.
    pub mode_note: Option<String>,
}

/// What an agent says of itself before it is given anything to do.
#[derive(Debug, Clone)]
pub struct Probe {
    pub agent_name: Option<String>,
    pub agent_version: Option<String>,
    pub modes: Vec<String>,
    pub bypass: bool,
    /// The agent refused to open a session until someone signs in on its machine.
    pub sign_in_needed: bool,
}

/// Gives `work` to the agent. `permission` answers each of its questions with the id of one
/// offered option; `None`, a panic or an id not offered refuses.
pub async fn run<H, F>(agent: &Agent, work: Work, permission: H) -> Outcome
where
    H: Fn(PermissionRequest) -> F,
    F: Future<Output = Option<String>> + Send + 'static,
{
    let link = match Link::spawn(agent) {
        Ok(link) => link,
        Err(why) => return Outcome::not_started(why),
    };
    let mut session = Session::new(link);
    let ready = start(&mut session, agent, &work.cancel, async |session| {
        session.set_mode(&work.mode).await
    })
    .await;
    let end = match ready {
        Ok(()) => session.prompt(&work, &permission).await,
        Err(failure) => {
            let sign_in = failure.sign_in();
            let why = failure.why();
            let why = if sign_in {
                format!("il faut s’identifier sur la machine de l’agent : {why}")
            } else {
                why
            };
            End::NotStarted { why }
        }
    };
    let secrets = session.link.secrets.clone();
    let mode_note = session.mode_note();
    let mut outcome = Outcome {
        answer: if session.answer_cut {
            redact_cut(&session.answer, &secrets)
        } else {
            redact(&session.answer, &secrets)
        },
        tools: session.tools,
        truncated: session.truncated,
        agent_name: session.agent_name,
        agent_version: session.agent_version,
        mode: session.modes.current(),
        mode_note,
        end,
    };
    let stderr = session.link.stop().await;
    if let End::Unknown { why } | End::NotStarted { why } = &mut outcome.end {
        *why = redact(why, &secrets);
        if !stderr.is_empty() {
            why.push_str(&format!(" (sa sortie d’erreur : {stderr})"));
        }
    }
    outcome
}

/// Starts the agent, opens a session and stops it. No prompt is sent.
pub async fn probe(agent: &Agent, cancel: CancellationToken) -> Result<Probe, String> {
    let mut session = Session::new(Link::spawn(agent)?);
    let opened = start(&mut session, agent, &cancel, async |_| Ok(())).await;
    let modes = session.modes.choices();
    let found = Probe {
        agent_name: session.agent_name.clone(),
        agent_version: session.agent_version.clone(),
        bypass: modes.iter().any(|mode| is_bypass(&mode.id)),
        modes: modes.into_iter().map(|mode| mode.id).collect(),
        sign_in_needed: opened.as_ref().is_err_and(Failure::sign_in),
    };
    let secrets = session.link.secrets.clone();
    let stderr = session.link.stop().await;
    match opened {
        Err(failure) if !failure.sign_in() => {
            let why = redact(&failure.why(), &secrets);
            Err(format!("{why} {stderr}").trim().to_owned())
        }
        _ => Ok(found),
    }
}

/// Opens the session and runs `then`, within the startup time.
async fn start(
    session: &mut Session,
    agent: &Agent,
    cancel: &CancellationToken,
    then: impl AsyncFnOnce(&mut Session) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let steps = async {
        session.open(&agent.cwd).await?;
        then(session).await
    };
    let stopped = |why: &str| Err(Failure::Link(why.into()));
    tokio::select! {
        biased;
        _ = cancel.cancelled() => stopped("arrêté avant l’envoi"),
        done = tokio::time::timeout(agent.startup, steps) => {
            done.unwrap_or_else(|_| stopped(TOO_SLOW))
        }
    }
}

impl Outcome {
    fn not_started(why: String) -> Self {
        Self {
            end: End::NotStarted { why },
            answer: String::new(),
            tools: Vec::new(),
            truncated: false,
            agent_name: None,
            agent_version: None,
            mode: None,
            mode_note: None,
        }
    }
}
