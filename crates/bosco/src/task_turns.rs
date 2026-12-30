//! A task turn: a conversation of a persona with nobody there (a delegation, a task of the board,
//! a scheduled one), from its opening to its end. It holds what its calls are judged against,
//! journals those that leave, keeps what was refused to it or got no answer, and says what it
//! comes to for its task. The gate ([`crate::grants`]) says what may run.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use bosco_engine::{AttemptCallOutcome, DelegationEnd, Engine};
use withnav_harness::agent::host::{GateQuery, SuppliedRequest};
use withnav_harness::bus::event::EventEnvelope;
use withnav_harness::error::ToolError;
use withnav_harness::tools::{ToolResult, ToolStatus};

use crate::personas::OUTSIDE_TOOLS;

/// The calls refused to one task turn before the next one ends it.
pub(crate) const MAX_REFUSALS: usize = 3;
/// What a persona starts its answer with when the refusals leave it no way to do the job.
pub(crate) const CANNOT_GO_ON: &str = "BLOQUÉ";
/// The most characters of a blocked task's reason, and of a command kept as evidence.
const MAX_REASON: usize = 2000;
const MAX_COMMAND: usize = 200;
/// The most characters of one command in a blocked task's reason.
const MAX_SHOWN: usize = 80;

/// The task turns of one persona in service, by session. Kept while it is served, so that a
/// conversation never gains the owner's presence later.
#[derive(Debug, Default)]
pub struct TaskTurns {
    turns: Mutex<BTreeMap<String, Arc<TaskTurn>>>,
    /// The calls of the owner's own conversations, by session.
    owners: Mutex<BTreeMap<String, Calls>>,
}

/// The MCP calls of one conversation or task turn that may act: those on their way, by call id,
/// and those no answer came to, each as its tool and arguments.
#[derive(Debug, Default)]
struct Calls {
    sent: BTreeMap<String, (String, serde_json::Value)>,
    unanswered: Vec<(String, serde_json::Value)>,
}

/// Whether a call of `tool` left without an answer may have changed something.
pub(crate) fn may_have_acted(tool: &str, only_reads: bool) -> bool {
    tool.starts_with("mcp__") && !only_reads
}

impl Calls {
    fn departs(&mut self, call_id: &str, query: &GateQuery<'_>) {
        if may_have_acted(query.tool, query.only_reads) {
            let call = (query.tool.to_owned(), query.args.clone());
            self.sent.insert(call_id.to_owned(), call);
        }
    }

    /// The tool of the call `call_id` when no answer came to it. A call that succeeds settles
    /// the doubt on the same one.
    fn finished(&mut self, call_id: &str, result: &ToolResult) -> Option<&str> {
        let call = self.sent.remove(call_id)?;
        if result.unanswered {
            self.unanswered.push(call);
            return self.unanswered.last().map(|(tool, _)| tool.as_str());
        }
        if result.status == ToolStatus::Ok {
            self.unanswered.retain(|held| *held != call);
        }
        None
    }

    fn unanswered(&self, tool: &str, args: &serde_json::Value) -> bool {
        self.unanswered
            .iter()
            .any(|(held, with)| held == tool && with == args)
    }
}

impl TaskTurns {
    /// Makes `session` a task turn, before its first prompt: nobody answers it.
    pub(crate) fn open(&self, session: &str, opening: Opening) -> Arc<TaskTurn> {
        let turn = Arc::new(TaskTurn {
            journal: OnceLock::new(),
            work: Mutex::new(Some(Work {
                opening,
                ..Work::default()
            })),
        });
        lock(&self.turns).insert(session.to_owned(), Arc::clone(&turn));
        turn
    }

    /// The task turn `session` is or was; `None` for the owner's conversation.
    pub(crate) fn get(&self, session: &str) -> Option<Arc<TaskTurn>> {
        lock(&self.turns).get(session).cloned()
    }

    /// Notes a call about to leave the owner's conversation.
    pub(crate) fn departs(&self, query: &GateQuery<'_>) {
        if let Some(id) = query.call_id {
            let mut owners = lock(&self.owners);
            let calls = owners.entry(query.session.to_owned()).or_default();
            calls.departs(id, query);
        }
    }

    /// The result of a call of the owner's conversation `session`.
    pub(crate) fn finished(&self, session: &str, call_id: &str, result: &ToolResult) {
        if let Some(calls) = lock(&self.owners).get_mut(session) {
            calls.finished(call_id, result);
        }
    }

    /// What a call of a helper of conversation `caller` came to, kept as one of its own: the
    /// same doubt, and the same call succeeding settles it.
    pub(crate) fn helper_finished(
        &self,
        caller: &str,
        tool: &str,
        args: &serde_json::Value,
        result: &ToolResult,
    ) {
        if may_have_acted(tool, false) {
            let mut owners = lock(&self.owners);
            let calls = owners.entry(caller.to_owned()).or_default();
            let call = (tool.to_owned(), args.clone());
            calls.sent.insert(String::new(), call);
            calls.finished("", result);
        }
    }

    /// Puts back in doubt, for the owner's conversation `session` as it is resumed, the calls
    /// the stored events, its own and its helpers', say left and never came back: a Bosco cut in
    /// the middle of a turn forgets the turn and this doubt with it, not the events.
    pub(crate) fn recall(&self, session: &str, events: &[EventEnvelope]) {
        // A call id is its own conversation's.
        let mut open: Vec<((&str, _), (String, serde_json::Value))> = Vec::new();
        for event in events {
            let payload = &event.payload;
            let Some(id) = payload["tool_call_id"].as_str() else {
                continue;
            };
            let id = (id, event.session_id);
            match event.kind.as_str() {
                "tool.pre_call" => {
                    if let Some(tool) = payload["name"].as_str()
                        && may_have_acted(tool, false)
                    {
                        open.push((id, (tool.to_owned(), payload["args"].clone())));
                    }
                }
                "tool.post_call" => {
                    if let Some(at) = open.iter().rposition(|(held, _)| *held == id) {
                        let (_, call) = open.remove(at);
                        // As in [`Calls::finished`]: the same call succeeding settles it.
                        if payload["status"] == "ok" {
                            open.retain(|(_, held)| *held != call);
                        }
                    }
                }
                _ => {}
            }
        }
        if !open.is_empty() {
            let mut owners = lock(&self.owners);
            let calls = owners.entry(session.to_owned()).or_default();
            calls.unanswered = open.into_iter().map(|(_, call)| call).collect();
        }
    }

    /// Whether this very call left the owner's conversation `session` and nothing says what
    /// came of it.
    pub(crate) fn unanswered(&self, session: &str, tool: &str, args: &serde_json::Value) -> bool {
        lock(&self.owners)
            .get(session)
            .is_some_and(|calls| calls.unanswered(tool, args))
    }
}

/// What a task turn is opened with.
#[derive(Debug, Default)]
pub(crate) struct Opening {
    /// What the permission flow judges the turn's calls against, if it has one.
    pub request: Option<SuppliedRequest>,
}

/// What a task conversation is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Standing {
    /// Its turn runs with what its persona is granted, the shell and `fetch` included.
    Running,
    Over,
}

/// One task turn.
pub struct TaskTurn {
    /// The task's attempt its calls are journaled in. It stays once the turn is over: a harness
    /// turn a timed-out waiter left running still hits the durable lock fence.
    journal: OnceLock<Journal>,
    /// `None` once the turn is over: the conversation stays one nobody attends, with no shell.
    work: Mutex<Option<Work>>,
}

impl std::fmt::Debug for TaskTurn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskTurn").finish_non_exhaustive()
    }
}

impl TaskTurn {
    /// Journals every call from now on in `task`'s attempt of `generation`.
    pub(crate) fn journal(&self, engine: Engine, task: String, generation: u64) {
        let _ = self.journal.set(Journal {
            engine,
            task,
            generation,
            pending: Mutex::default(),
            failed: AtomicBool::new(false),
        });
    }

    pub(crate) fn standing(&self) -> Standing {
        match lock(&self.work).as_ref() {
            None => Standing::Over,
            Some(_) => Standing::Running,
        }
    }

    /// What the running turn's calls are judged against.
    pub(crate) fn request(&self) -> Option<SuppliedRequest> {
        lock(&self.work).as_ref()?.opening.request.clone()
    }

    /// Whether the refusals have ended the running turn.
    pub(crate) fn closed(&self) -> bool {
        lock(&self.work)
            .as_ref()
            .is_some_and(|work| work.refused.len() > MAX_REFUSALS)
    }

    /// Whether this very call left once in this turn and nothing says what came of it.
    pub(crate) fn unanswered(&self, query: &GateQuery<'_>) -> bool {
        query.call_id.is_some()
            && lock(&self.work)
                .as_ref()
                .is_some_and(|work| work.calls.unanswered(query.tool, query.args))
    }

    /// Writes down a call about to leave, in the journal and in the turn; `false` when the
    /// journal cannot take it, so it must not leave.
    pub(crate) fn departs(&self, query: &GateQuery<'_>) -> bool {
        if let Some(journal) = self.journal.get()
            && !query.call_id.is_some_and(|id| journal.departs(id, query))
        {
            return false;
        }
        if let (Some(work), Some(id)) = (lock(&self.work).as_mut(), query.call_id) {
            if OUTSIDE_TOOLS.contains(&query.tool) {
                let what = command_of(query.args).unwrap_or_default();
                let command = format!("{} : {what}", query.tool);
                work.running.insert(id.to_owned(), command);
            } else {
                work.calls.departs(id, query);
            }
        }
        true
    }

    /// Keeps a refused call, `what` it named and `why` in the owner's words. Returns how many
    /// the running turn has had; `None` once it is over.
    pub(crate) fn refused(&self, tool: &str, what: Option<&str>, why: String) -> Option<usize> {
        let mut work = lock(&self.work);
        let work = work.as_mut()?;
        work.refuse(tool, what, why);
        Some(work.refused.len())
    }

    /// The result of a call: what the turn did, and the end of its journal entry.
    pub(crate) fn finished(&self, call_id: &str, result: &ToolResult) {
        if let Some(work) = lock(&self.work).as_mut() {
            work.finished(call_id, result);
        }
        if let Some(journal) = self.journal.get() {
            journal.finished(call_id, result);
        }
    }

    /// Ends the turn and says how its task ends, given how the turn did; secrets hidden by
    /// `hide`.
    pub(crate) fn settle(
        &self,
        persona: &str,
        end: DelegationEnd,
        hide: &dyn Fn(&str) -> String,
    ) -> DelegationEnd {
        match lock(&self.work).take() {
            Some(work) => work.settle(persona, end, hide),
            None => end,
        }
    }
}

/// One call a task turn was refused: the command or address when it has one, and
/// why, in the owner's words.
struct Refused {
    tool: String,
    what: Option<String>,
    why: String,
}

/// What a running task turn was opened with, was refused and did on its own.
#[derive(Default)]
struct Work {
    opening: Opening,
    /// Its calls that may act: one that got no answer is never sent again in this turn.
    calls: Calls,
    refused: Vec<Refused>,
    /// A call was refused and nothing has succeeded since.
    stuck: bool,
    /// The shell and fetch calls being run, by call id, as written.
    running: BTreeMap<String, String>,
    /// Those that ran: the call, its outcome, what let it run.
    ran: Vec<(String, String, String)>,
}

impl Work {
    fn refuse(&mut self, tool: &str, what: Option<&str>, why: String) {
        self.refused.push(Refused {
            tool: tool.to_owned(),
            what: what.map(str::to_owned),
            why,
        });
        self.stuck = true;
    }

    fn finished(&mut self, call_id: &str, result: &ToolResult) {
        self.stuck &= result.status != ToolStatus::Ok;
        if let Some(tool) = self.calls.finished(call_id, result) {
            let unknown = (
                tool.to_owned(),
                "résultat inconnu".to_owned(),
                String::new(),
            );
            self.ran.push(unknown);
        }
        let message = result.error.as_ref().map_or("", |e| e.message.as_str());
        if self.refused.len() > MAX_REFUSALS {
            self.running.remove(call_id);
            return;
        }
        // Past every check: this machine has no shell to run it with.
        if message.contains("bash tool unavailable") {
            let why = "le shell n'est pas utilisable sur cette machine";
            self.refuse("bash", None, why.to_owned());
        }
        if let Some(call) = self.running.remove(call_id) {
            if result.never_started() {
                return;
            }
            let outcome = match result.status {
                ToolStatus::Ok => "réussi",
                ToolStatus::Interrupted => "résultat inconnu",
                _ if message == ToolError::Canceled.to_string() => "résultat inconnu",
                _ => "en échec",
            };
            let by = match result.metadata["approved_by"].as_str() {
                Some("rule") => ", autorisé par votre règle",
                Some("flow") => ", autorisé par le jugement",
                _ => "",
            };
            self.ran.push((call, outcome.to_owned(), by.to_owned()));
        }
    }

    /// What ran on its own and what was refused join the evidence. A turn that had a refusal
    /// is blocked when it stopped on a question, says it cannot go on, or got nothing done since;
    /// otherwise whether what it did replaces the refused call is not knowable, and the answer
    /// itself lists the refusals.
    fn settle(
        mut self,
        persona: &str,
        end: DelegationEnd,
        hide: &dyn Fn(&str) -> String,
    ) -> DelegationEnd {
        // A call still running when the turn ended may or may not have acted.
        for call in std::mem::take(&mut self.running).into_values() {
            self.ran
                .push((call, "résultat inconnu".to_owned(), String::new()));
        }
        let mut lines: Vec<String> = self
            .ran
            .iter()
            .map(|(call, outcome, by)| {
                let call: String = hide(call).chars().take(MAX_COMMAND).collect();
                format!("lancé : {call} → {outcome}{by}")
            })
            .collect();
        let shown = |text: &str| -> String { hide(text).chars().take(MAX_SHOWN).collect() };
        let refused: Vec<String> = self
            .refused
            .iter()
            .map(|call| match &call.what {
                Some(what) => format!("{} : {} ({})", call.tool, shown(what), call.why),
                None => format!("{} : {}", call.tool, call.why),
            })
            .collect();
        let done: Vec<String> = self
            .ran
            .iter()
            .map(|(call, outcome, _)| format!("{} ({outcome})", shown(call)))
            .collect();
        let done = match done.is_empty() {
            true => "aucune commande".to_owned(),
            false => done.join(" ; "),
        };
        // Written by the model, so offered to be read, never as something to run blindly.
        let mut his: Vec<String> = self
            .refused
            .iter()
            .filter_map(|call| call.what.as_deref().map(shown))
            .collect();
        his.dedup();
        let his = match his.is_empty() {
            true => String::new(),
            false => format!(
                ". Si vous voulez ces actions, relisez-les et lancez-les vous-même : {}",
                his.join(" ; ")
            ),
        };
        lines.extend(refused.iter().map(|line| format!("refusé : {line}")));
        let listed = refused.join(" ; ");
        let blocked = |said: &str, evidence| {
            let said = match said.is_empty() {
                true => String::new(),
                false => {
                    let said: String = hide(said).chars().take(MAX_REASON / 4).collect();
                    format!(". Ensuite : {said}")
                }
            };
            DelegationEnd::Blocked {
                reason: format!(
                    "{persona} n'a pas pu continuer sans vous. Fait : {done}. Refusé : {listed}{his}{said}"
                )
                .chars()
                .take(MAX_REASON)
                .collect(),
                evidence,
            }
        };
        match end {
            DelegationEnd::Done {
                answer,
                mut evidence,
            } => {
                evidence.extend(lines);
                let said = answer.trim().strip_prefix(CANNOT_GO_ON);
                if refused.is_empty() {
                    DelegationEnd::Done { answer, evidence }
                } else if said.is_some() || self.stuck || refused.len() > MAX_REFUSALS {
                    let said = said.unwrap_or(&answer).trim_start_matches([' ', ':']);
                    blocked(said, evidence)
                } else {
                    let answer = format!("{answer}\n\nRefusé pendant ce travail : {listed}");
                    DelegationEnd::Done { answer, evidence }
                }
            }
            // What the turn stopped on is still said, after what was refused before it.
            DelegationEnd::Blocked {
                reason,
                mut evidence,
            } => {
                evidence.extend(lines);
                if refused.is_empty() {
                    DelegationEnd::Blocked { reason, evidence }
                } else {
                    blocked(&reason, evidence)
                }
            }
            DelegationEnd::Failed {
                reason,
                mut evidence,
            } => {
                evidence.extend(lines);
                // The refusals ended this turn; losing its last answer changes nothing to that.
                if refused.len() > MAX_REFUSALS {
                    blocked(&reason, evidence)
                } else {
                    DelegationEnd::Failed { reason, evidence }
                }
            }
            DelegationEnd::Cancelled {
                reason,
                mut evidence,
            } => {
                evidence.extend(lines);
                DelegationEnd::Cancelled { reason, evidence }
            }
        }
    }
}

/// The command or address a call names.
pub(crate) fn command_of(args: &serde_json::Value) -> Option<&str> {
    ["command", "url"]
        .iter()
        .find_map(|key| args.get(*key)?.as_str())
}

/// The durable record of the calls of one task attempt: written before a call leaves, closed
/// when it comes back.
struct Journal {
    engine: Engine,
    task: String,
    generation: u64,
    /// The calls gone and not yet back, by call id.
    pending: Mutex<BTreeSet<String>>,
    failed: AtomicBool,
}

impl Journal {
    /// `false` when the call cannot be recorded.
    fn departs(&self, call_id: &str, query: &GateQuery<'_>) -> bool {
        let mut pending = lock(&self.pending);
        if self.failed.load(Ordering::Relaxed) {
            return false;
        }
        let (engine, task, generation) = (self.engine.clone(), self.task.clone(), self.generation);
        let (call, name) = (call_id.to_owned(), query.tool.to_owned());
        let only_reads = query.only_reads;
        let recorded = committed(async move {
            engine
                .record_attempt_call_dispatched(&task, generation, &call, &name, only_reads)
                .await
        });
        if recorded.is_none() {
            // The writer may still commit after the timeout; never reuse an ambiguous slot.
            self.failed.store(true, Ordering::Relaxed);
        }
        let recorded = matches!(recorded, Some(Ok(true)));
        if recorded {
            pending.insert(call_id.to_owned());
        }
        recorded
    }

    fn finished(&self, call_id: &str, result: &ToolResult) {
        let mut pending = lock(&self.pending);
        if !pending.remove(call_id) {
            return;
        }
        let outcome = match result.status {
            ToolStatus::Ok => AttemptCallOutcome::Ok,
            ToolStatus::Error if result.unanswered => AttemptCallOutcome::Interrupted,
            ToolStatus::Error
                if result.error.as_ref().is_some_and(|error| {
                    error.code == "tool_error" && error.message == ToolError::Canceled.to_string()
                }) =>
            {
                AttemptCallOutcome::Interrupted
            }
            ToolStatus::Error => AttemptCallOutcome::Error,
            ToolStatus::Denied => AttemptCallOutcome::NotStarted,
            ToolStatus::Interrupted if result.never_started() => AttemptCallOutcome::NotStarted,
            ToolStatus::Interrupted => AttemptCallOutcome::Interrupted,
        };
        let (engine, task, generation) = (self.engine.clone(), self.task.clone(), self.generation);
        let call = call_id.to_owned();
        let settled = committed(async move {
            engine
                .settle_attempt_call(&task, generation, &call, outcome)
                .await
        });
        if !matches!(settled, Some(Ok(()))) {
            self.failed.store(true, Ordering::Relaxed);
            tracing::warn!(task = self.task, "could not settle a delegated tool call");
        }
    }
}

// The gate must observe commit before it returns. Use the existing engine writer even on a
// single-threaded host runtime, where blocking on a spawned runtime task would deadlock.
fn committed<T: Send + 'static>(future: impl Future<Output = T> + Send + 'static) -> Option<T> {
    let runtime = tokio::runtime::Handle::try_current().ok()?;
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let _ = send.send(runtime.block_on(future));
        })
        .ok()?;
    receive.recv_timeout(std::time::Duration::from_secs(2)).ok()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn journal_returns_without_waiting_for_a_stalled_writer() {
        // Given a writer waiting for a signal the caller sends only after returning.
        let (release, stalled) = tokio::sync::oneshot::channel();
        // When journal waits on that writer, then it times out without joining it.
        assert_eq!(committed(async move { stalled.await.ok() }), None);
        release.send(()).unwrap();
    }
}
