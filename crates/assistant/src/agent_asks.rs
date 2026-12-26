//! The permission questions of the outside agents' running works. Each lives in memory with its
//! run and takes one answer: the owner's, its deadline's, or none when the agent withdraws it or
//! the run ends. Nothing here outlives the process, so nothing can grant anything later.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use assistant_api::web::{AgentAsk, AgentAskPart, AgentAsks, AgentDecision};
use assistant_core::time::quiet::{QuietHours, card_deadline};
use assistant_core::time::zone::Zone;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use withnav_harness::permission::decisions;

use crate::acp::PermissionRequest;

/// Questions of one run waiting at once; past it they are refused.
const MAX_WAITING: usize = 8;
/// Answered ids remembered, to say what became of a late answer.
const MAX_PAST: usize = 64;
/// Answers of one run kept word for word; older ones are only counted.
const MAX_KEPT: usize = 20;
/// The most cards of one question whose outcome is unknown.
const MAX_LOST: u8 = 3;
const MAX_WHAT: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Settled {
    Allowed,
    Refused,
    Expired,
    Withdrawn,
    /// Refused unasked: too many were waiting.
    Over,
    /// The agent changed the call while it waited.
    Changed,
}

impl Settled {
    pub(crate) fn allowed(self) -> bool {
        self == Self::Allowed
    }

    pub(crate) fn by(self) -> &'static str {
        match self {
            Self::Allowed | Self::Refused => "vous",
            Self::Expired => "délai",
            Self::Withdrawn => "retirée",
            Self::Over => "limite",
            Self::Changed => "appel changé",
        }
    }

    /// What became of the question, as the owner is told.
    pub(crate) fn words(self) -> &'static str {
        match self {
            // His answer: nothing proves the agent received it.
            Self::Allowed => "✅ Vous avez autorisé une fois.",
            Self::Refused => "❌ Refusé.",
            Self::Expired => "⌛ Sans réponse à temps : refusé.",
            Self::Withdrawn => "Demande retirée : l’agent ne l’attend plus.",
            Self::Over => "❌ Refusé : trop de demandes en attente.",
            Self::Changed => "❌ Refusé : l’appel a changé pendant l’attente.",
        }
    }
}

/// Why an answer granted nothing.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum NotAnswered {
    /// No such question of that task waits; what became of it, when still known.
    Gone(Option<Settled>),
    /// It can only be refused.
    RefusalOnly(String),
}

impl NotAnswered {
    pub(crate) fn words(&self) -> String {
        match self {
            Self::Gone(Some(how)) => format!(
                "Cette demande n’attend plus, rien de plus n’est accordé. {}",
                how.words()
            ),
            Self::Gone(None) => "Cette demande n’existe pas ou plus (Bosco a redémarré, ou le \
                travail est terminé) : rien n’est accordé."
                .into(),
            Self::RefusalOnly(why) => format!("{why} : vous pouvez seulement refuser."),
        }
    }
}

/// What one run was answered: the last ones word for word, and how many of each.
#[derive(Debug, Default)]
pub(crate) struct Record {
    pub last: VecDeque<(String, Settled)>,
    pub allowed: usize,
    pub refused: usize,
}

impl Record {
    fn add(&mut self, what: String, how: Settled) {
        match how.allowed() {
            true => self.allowed += 1,
            false => self.refused += 1,
        }
        if self.last.len() == MAX_KEPT {
            self.last.pop_front();
        }
        self.last.push_back((what, how));
    }
}

struct Run {
    title: String,
    agent: String,
    record: Record,
}

struct Open {
    ask: AgentAsk,
    misleading: bool,
    /// The one `allow_once` option offered.
    once: Option<String>,
    what: String,
    expires: SystemTime,
    settled: watch::Sender<Option<Settled>>,
    changed: CancellationToken,
    /// Sent to the owner's phone, or being sent.
    told: bool,
    /// Cards whose outcome nobody knows: each may be on his phone.
    lost: u8,
}

#[derive(Default)]
struct State {
    runs: HashMap<String, Run>,
    open: Vec<Open>,
    past: VecDeque<(String, String, Settled)>,
}

impl State {
    fn settle(&mut self, id: &str, how: Settled) {
        let Some(index) = self.open.iter().position(|open| open.ask.id == id) else {
            return;
        };
        let open = self.open.remove(index);
        if let Some(run) = self.runs.get_mut(&open.ask.task_id) {
            run.record.add(open.what, how);
        }
        if self.past.len() == MAX_PAST {
            self.past.pop_front();
        }
        self.past.push_back((id.into(), open.ask.task_id, how));
        open.settled.send_replace(Some(how));
    }
}

/// A question to put before the owner on his phone.
pub(crate) struct Untold {
    pub ask: AgentAsk,
    pub misleading: bool,
    pub settled: watch::Receiver<Option<Settled>>,
}

/// A question as its run waits on it. Dropping it, as the client does with a withdrawn request
/// or at the end of a turn, withdraws the question.
pub(crate) struct Waiting {
    asks: Arc<Asks>,
    id: String,
    once: Option<String>,
    expires: SystemTime,
    settled: watch::Receiver<Option<Settled>>,
    changed: CancellationToken,
}

impl Waiting {
    /// The option to answer the agent with; `None` refuses.
    pub(crate) async fn answered(mut self) -> Option<String> {
        let left = self
            .expires
            .duration_since(SystemTime::now())
            .unwrap_or_default();
        let how = {
            let wait = self.settled.wait_for(Option::is_some);
            tokio::select! {
                biased;
                _ = self.changed.cancelled() => Some(Settled::Changed),
                done = tokio::time::timeout(left, wait) => done.is_err().then_some(Settled::Expired),
            }
        };
        if let Some(how) = how {
            self.asks.state().settle(&self.id, how);
            self.asks.tell();
        }
        let allowed = self.settled.borrow().is_some_and(Settled::allowed);
        self.once.take().filter(|_| allowed)
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let how = match self.changed.is_cancelled() {
            true => Settled::Changed,
            false => Settled::Withdrawn,
        };
        self.asks.state().settle(&self.id, how);
        self.asks.tell();
    }
}

#[derive(Default)]
pub(crate) struct Asks {
    state: Mutex<State>,
    changed: watch::Sender<()>,
    /// Shorter wait, set by a test that cannot wait out a card's deadline.
    limit: Mutex<Option<Duration>>,
}

impl Asks {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self) {
        self.changed.send_replace(());
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub(crate) fn set_limit(&self, limit: Duration) {
        *self.limit.lock().unwrap_or_else(PoisonError::into_inner) = Some(limit);
    }

    /// When a question asked now is refused for lack of an answer: a card's deadline, quiet
    /// hours included.
    pub(crate) fn deadline(&self, quiet: &QuietHours, zone: &dyn Zone) -> SystemTime {
        let now = SystemTime::now();
        if let Some(limit) = *self.limit.lock().unwrap_or_else(PoisonError::into_inner) {
            return now + limit;
        }
        card_deadline(now.into(), false, quiet, zone)
            .map_or_else(|_| now + Duration::from_secs(3600), SystemTime::from)
    }

    /// Opens the questions of the run of `task`.
    pub(crate) fn begin(&self, task: &str, title: &str, agent: &str) {
        let run = Run {
            title: title.into(),
            agent: agent.into(),
            record: Record::default(),
        };
        self.state().runs.insert(task.into(), run);
    }

    /// Ends the run of `task`: what still waits is withdrawn. Returns all that was decided.
    pub(crate) fn end(&self, task: &str) -> Record {
        let mut state = self.state();
        let waiting: Vec<String> = state
            .open
            .iter()
            .filter(|open| open.ask.task_id == task)
            .map(|open| open.ask.id.clone())
            .collect();
        for id in waiting {
            state.settle(&id, Settled::Withdrawn);
        }
        let run = state.runs.remove(task);
        drop(state);
        self.tell();
        run.map(|run| run.record).unwrap_or_default()
    }

    /// Takes a question of the run of `task`; `None` refuses it at once.
    pub(crate) fn ask(
        self: &Arc<Self>,
        task: &str,
        request: PermissionRequest,
        expires: SystemTime,
    ) -> Option<Waiting> {
        let shown = crate::telegram::shown_call(&request.call);
        let what = what(&request.call);
        let mut allow = request.options.iter().filter(|o| o.kind == "allow_once");
        // An id two options share could select the other one.
        let option = match (allow.next(), allow.next()) {
            (Some(one), None) if request.options.iter().filter(|o| o.id == one.id).count() == 1 => {
                Some(one)
            }
            _ => None,
        };
        let once = option.map(|option| option.id.clone());
        let why_not = if request.incomplete {
            Some("La demande n’est pas montrée en entier")
        } else if once.is_none() {
            Some("L’agent ne propose pas d’autoriser une seule fois")
        } else {
            None
        };
        let once = once.filter(|_| why_not.is_none());
        let allow_name = option
            .filter(|option| why_not.is_none() && !option.name.trim().is_empty())
            .map(|option| crate::telegram::shown_line(&option.name));
        let id = ulid::Ulid::generate().to_string();
        let (settled, receiver) = watch::channel(None);
        let mut state = self.state();
        let waiting = state.open.iter().filter(|o| o.ask.task_id == task).count();
        let run = state.runs.get_mut(task)?;
        if waiting >= MAX_WAITING {
            run.record.add(what, Settled::Over);
            return None;
        }
        let ask = AgentAsk {
            id: id.clone(),
            task_id: task.into(),
            task_title: run.title.clone(),
            agent: run.agent.clone(),
            parts: shown.parts,
            can_allow: why_not.is_none(),
            why_not: why_not.map(Into::into),
            allow_name,
            masked: request.masked || shown.masked,
            expires_at: rfc3339(expires),
        };
        state.open.push(Open {
            ask,
            changed: request.changed.clone(),
            misleading: shown.misleading,
            once: once.clone(),
            what,
            expires,
            settled,
            told: false,
            lost: 0,
        });
        drop(state);
        self.tell();
        Some(Waiting {
            asks: Arc::clone(self),
            id,
            once,
            expires,
            settled: receiver,
            changed: request.changed,
        })
    }

    /// The owner's answer to the question `id` of `task`: the first one counts.
    pub(crate) fn answer(&self, id: &str, task: &str, allow: bool) -> Result<Settled, NotAnswered> {
        let mut state = self.state();
        let Some(open) = state
            .open
            .iter()
            .find(|open| open.ask.id == id && open.ask.task_id == task)
        else {
            let past = state.past.iter().find(|(p, t, _)| p == id && t == task);
            return Err(NotAnswered::Gone(past.map(|(.., how)| *how)));
        };
        let how = if open.changed.is_cancelled() {
            Settled::Changed
        } else if SystemTime::now() >= open.expires {
            Settled::Expired
        } else if !allow {
            Settled::Refused
        } else if open.once.is_some() {
            Settled::Allowed
        } else {
            return Err(NotAnswered::RefusalOnly(
                open.ask.why_not.clone().unwrap_or_default(),
            ));
        };
        state.settle(id, how);
        drop(state);
        self.tell();
        match how {
            Settled::Expired | Settled::Changed => Err(NotAnswered::Gone(Some(how))),
            how => Ok(how),
        }
    }

    /// What waits. With `task`, its questions carry their whole call and its answers come too;
    /// without, a short summary of every question.
    pub(crate) fn list(&self, task: Option<&str>) -> AgentAsks {
        let state = self.state();
        let asks = state
            .open
            .iter()
            .filter(|open| task.is_none_or(|task| open.ask.task_id == task))
            .map(|open| AgentAsk {
                parts: task.map_or_else(Vec::new, |_| open.ask.parts.clone()),
                ..open.ask.clone()
            })
            .collect();
        let decided = task
            .and_then(|task| Some((task, state.runs.get(task)?)))
            .into_iter()
            .flat_map(|(task, run)| {
                run.record
                    .last
                    .iter()
                    .map(move |(what, how)| AgentDecision {
                        task_id: task.into(),
                        what: what.clone(),
                        allowed: how.allowed(),
                        by: how.by().into(),
                    })
            })
            .collect();
        AgentAsks { asks, decided }
    }

    /// Gives the question `id`, if it still waits, to the phone once more: the card it was on
    /// no longer answers.
    pub(crate) fn send_again(&self, id: &str) {
        let mut state = self.state();
        let Some(open) = state.open.iter_mut().find(|open| open.ask.id == id) else {
            return;
        };
        open.told = false;
        drop(state);
        self.tell();
    }

    /// Counts a card of `id` that may or may not have reached him; `false` once
    /// [`MAX_LOST`] did, so that a failing Telegram cannot fill his phone.
    pub(crate) fn lost(&self, id: &str) -> bool {
        let mut state = self.state();
        let Some(open) = state.open.iter_mut().find(|open| open.ask.id == id) else {
            return false;
        };
        open.lost = open.lost.saturating_add(1);
        open.lost < MAX_LOST
    }

    /// The questions not yet sent to the phone, each given once.
    pub(crate) fn take_untold(&self) -> Vec<Untold> {
        let mut state = self.state();
        let untold = state.open.iter_mut().filter(|open| !open.told);
        untold
            .map(|open| {
                open.told = true;
                Untold {
                    ask: open.ask.clone(),
                    misleading: open.misleading,
                    settled: open.settled.subscribe(),
                }
            })
            .collect()
    }
}

/// The call in a few words, for the task's record.
fn what(call: &Value) -> String {
    // The command says what runs; a title is the agent's own summary of it.
    let what = ["/rawInput/command", "/title", "/kind"]
        .iter()
        .find_map(|at| call.pointer(at).and_then(Value::as_str))
        .unwrap_or("action sans nom");
    decisions::redact_text(what)
        .chars()
        .filter(|c| !c.is_control() && !assistant_core::display::invisible(*c))
        .take(MAX_WHAT)
        .collect()
}

fn rfc3339(at: SystemTime) -> String {
    OffsetDateTime::from(at)
        .format(&Rfc3339)
        .unwrap_or_default()
}

/// One part of the shown call.
pub(crate) fn part(label: &str, text: String) -> AgentAskPart {
    AgentAskPart {
        label: label.into(),
        text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use assistant_core::time::zone::PARIS;

    // Given quiet hours, those of the moment or not
    // When a question is asked
    // Then it waits as long as a card asked at the same moment would
    #[test]
    fn a_question_waits_as_long_as_a_card() {
        let now = OffsetDateTime::now_utc().time().hour();
        let hours = |from: u8, to: u8| {
            QuietHours::parse(
                &format!("{:02}:00", from % 24),
                &format!("{:02}:00", to % 24),
            )
            .unwrap()
        };
        // One window holds the present moment in Paris (UTC+1 or +2), one does not.
        for quiet in [hours(now, now + 5), hours(now + 8, now + 10)] {
            let card = card_deadline(OffsetDateTime::now_utc(), false, &quiet, &PARIS).unwrap();
            let asked = OffsetDateTime::from(Asks::default().deadline(&quiet, &PARIS));
            assert!(
                (asked - card).abs() < time::Duration::seconds(5),
                "{asked} {card}"
            );
        }
    }
}
