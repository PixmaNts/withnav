//! What Bosco sends the owner on its own: the result of a task whose creation asked for it, a
//! question that waits for him (a workflow's, an outside agent's), an app he is proposed and what
//! an app he let write to him says. Each leaves as soon as it is due and at most once:
//! [`Inner::send_once`] is the only way out.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use bosco_core::api::web::ProposalItem;
use bosco_core::time::instant;
use bosco_engine::{Engine, EngineError, Sending};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

use super::place::Target;
use super::run_questions::{format_ask, pending_asks};
use super::state::asked_key;
use super::{ChannelError, Inner, clip, messages};
use crate::agent_asks::Untold;

/// The characters `encodeURIComponent` leaves unencoded, so a task id in the web app's page link
/// keeps the same form the app's own router produces.
const URI_COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// The most characters of a task's answer in its own result message.
const RESULT_CHARS: usize = 1500;
/// Appended to an answer cut to [`RESULT_CHARS`], pointing to the full result in the web app.
const RESULT_SUFFIX: &str = "… (suite dans l'interface web)";

/// The ended tasks looked at for a result to send.
const RESULT_SCAN: u32 = 50;
/// The results remembered as sent.
const RESULTS_KEPT: usize = 500;
/// Past this an app's message is left to the page: a Telegram set up later would deliver old news.
const STALE: Duration = Duration::from_secs(25 * 3600);

/// One thing the owner is sent without having written.
enum Outbound {
    /// The result of a task, under the key of the attempt that ended.
    Result {
        key: String,
        target: Target,
        text: String,
    },
    /// The question of a workflow's pending question, or an app's open proposal, under its id.
    Question { id: String, body: Value },
    /// A call an outside agent asks to make, answered by buttons while its work waits.
    AgentQuestion(Untold),
    /// What an app says to him.
    AppMessage { id: i64, body: Value },
}

impl Inner {
    /// Sends what is due now, at each turn of the channel. Agents' questions leave from a task of
    /// their own ([`Self::send_agent_questions`]), which the long read of the updates does not
    /// hold back.
    pub(super) async fn send_due(self: &Arc<Self>) {
        let results = self.results_due().await;
        self.send_all(results).await;
        let questions = self.questions_due().await;
        self.send_all(questions).await;
        let app_messages = self.app_messages_due().await;
        self.send_all(app_messages).await;
    }

    /// Sends the questions of outside agents not sent yet. Without a private chat they wait on
    /// the page alone.
    pub(super) async fn send_agent_questions(self: &Arc<Self>) {
        let (Some(_), Some(host)) = (self.config.private_chat, self.host.upgrade()) else {
            return;
        };
        let untold = host.agent_runs.asks.take_untold();
        let due = untold.into_iter().map(Outbound::AgentQuestion).collect();
        self.send_all(Ok(due)).await;
    }

    /// A failure is logged and holds back nothing else: the channel goes on answering.
    async fn send_all(self: &Arc<Self>, due: Result<Vec<Outbound>, ChannelError>) {
        let due = match due {
            Ok(due) => due,
            Err(error) => return tracing::warn!(%error, "what is due on Telegram was not read"),
        };
        for item in due {
            if let Err(error) = self.send_once(item).await {
                tracing::warn!(%error, "a message was not sent to Telegram");
            }
        }
    }

    /// Marks `item` just before it leaves, and takes the mark back only when nothing left: a
    /// refusal would repeat, and what may have reached him is never sent again.
    async fn send_once(self: &Arc<Self>, item: Outbound) -> Result<(), ChannelError> {
        if !self.mark(&item).await? {
            return Ok(());
        }
        let sent = self.leave(&item).await;
        self.settle_mark(&item, &sent).await?;
        sent
    }

    /// Writes down that `item` is leaving; `false` when it already left or may not any more.
    async fn mark(&self, item: &Outbound) -> Result<bool, ChannelError> {
        match item {
            Outbound::Result { key, .. } => self.update_state(|state| {
                let sent = state.results_sent.get_or_insert_default();
                let new = !sent.contains(key);
                if new {
                    sent.push(key.clone());
                }
                new
            }),
            Outbound::Question { id, .. } => self.update_state(|state| {
                state.asked.insert(asked_key(id), None).is_none()
            }),
            // Marked when taken from those not told yet: a question lives as long as this host.
            Outbound::AgentQuestion(_) => Ok(true),
            // Refused to one read, silenced, paused or of a version replaced since it was listed.
            Outbound::AppMessage { id, .. } => match self.engine.get() {
                Some(engine) => engine.claim_message(*id).await.map_err(unread),
                None => Ok(false),
            },
        }
    }

    async fn leave(self: &Arc<Self>, item: &Outbound) -> Result<(), ChannelError> {
        match item {
            Outbound::Result { target, text, .. } => self.send(target, text).await,
            Outbound::Question { body, .. } | Outbound::AppMessage { body, .. } => {
                self.send_message(body).await.map(drop)
            }
            Outbound::AgentQuestion(untold) => self.ask_agent_question(untold.clone()).await,
        }
    }

    /// What the try came to: the mark stays unless nothing left, and an app's page is told.
    async fn settle_mark(
        &self,
        item: &Outbound,
        sent: &Result<(), ChannelError>,
    ) -> Result<(), ChannelError> {
        let nothing_left = matches!(
            sent,
            Err(ChannelError::Unreachable(_) | ChannelError::RateLimited(_))
        );
        match item {
            Outbound::Result { key, .. } if nothing_left => self.update_state(|state| {
                if let Some(sent) = &mut state.results_sent {
                    sent.retain(|kept| kept != key);
                }
            }),
            Outbound::Question { id, .. } if nothing_left => self.update_state(|state| {
                state.asked.remove(&asked_key(id));
            }),
            Outbound::AgentQuestion(untold) if nothing_left => {
                let pause = match sent {
                    Err(ChannelError::RateLimited(wait)) => (*wait).max(self.retry),
                    _ => self.retry,
                };
                if let Some(host) = self.host.upgrade() {
                    let asks = Arc::clone(&host.agent_runs.asks);
                    let id = untold.ask.id.clone();
                    // Told again at once, it would be tried again at once.
                    tokio::spawn(async move {
                        tokio::time::sleep(pause).await;
                        asks.send_again(&id);
                    });
                }
                Ok(())
            }
            Outbound::AppMessage { id, .. } => {
                let Some(engine) = self.engine.get() else {
                    return Ok(());
                };
                let came = match sent {
                    Ok(()) => Sending::Sent,
                    Err(_) if nothing_left => Sending::NotLeft,
                    Err(_) => Sending::Failed,
                };
                engine.message_came_to(*id, came).await.map_err(unread)
            }
            Outbound::Result { .. } | Outbound::Question { .. } | Outbound::AgentQuestion(_) => {
                Ok(())
            }
        }
    }

    /// The results asked for of the tasks ended since the channel first looked, not sent yet.
    async fn results_due(&self) -> Result<Vec<Outbound>, ChannelError> {
        let (Some(chat_id), Some(engine)) = (self.config.private_chat, self.engine.get().cloned())
        else {
            return Ok(Vec::new());
        };
        let web_url = self.config.web_url.clone();
        let results =
            tokio::task::spawn_blocking(move || asked_results(&engine, web_url.as_deref()))
                .await
                .map_err(|_| ChannelError::Stopped)??;
        self.update_state(|state| {
            let Some(sent) = state.results_sent.as_mut() else {
                // What ended before is in the app: no burst of old answers.
                state.results_sent = Some(results.into_iter().map(|(key, _)| key).collect());
                return Vec::new();
            };
            let looked_at: HashSet<&str> = results.iter().map(|(key, _)| key.as_str()).collect();
            // One still looked at is never forgotten, or it would be sent again.
            let mut excess = sent.len().saturating_sub(RESULTS_KEPT);
            sent.retain(|key| {
                let forgotten = excess > 0 && !looked_at.contains(key.as_str());
                excess -= usize::from(forgotten);
                !forgotten
            });
            let target = Target {
                chat_id,
                topic: None,
            };
            results
                .into_iter()
                .filter(|(key, _)| !sent.contains(key))
                .map(|(key, text)| Outbound::Result { key, target, text })
                .collect()
        })
    }

    /// The pending questions and app proposals not sent yet; the sent ones no longer pending are
    /// forgotten.
    async fn questions_due(&self) -> Result<Vec<Outbound>, ChannelError> {
        let (Some(target), Some(engine)) = (self.ask_target(), self.engine.get().cloned()) else {
            return Ok(Vec::new());
        };
        let (questions, proposals) = tokio::task::spawn_blocking(move || {
            let mut proposals = engine.open_proposals().map_err(unread)?;
            proposals.retain(|proposal| proposal.kind == bosco_engine::apps::PROPOSAL);
            Ok::<_, ChannelError>((pending_asks(&engine)?, proposals))
        })
        .await
        .map_err(|_| ChannelError::Stopped)??;
        let pending: HashSet<String> = questions
            .iter()
            .map(|question| asked_key(&question.id))
            .chain(proposals.iter().map(|proposal| asked_key(&proposal.id)))
            .collect();
        let sent = self.update_state(|state| {
            state
                .asked
                .retain(|key, _| !key.starts_with("ask:") || pending.contains(key));
            state.asked.clone()
        })?;
        let fresh = questions
            .iter()
            .filter(|question| !sent.contains_key(&asked_key(&question.id)));
        let questions = fresh.map(|question| Outbound::Question {
            id: question.id.clone(),
            body: format_ask(question, self.zone()).body(&target),
        });
        let fresh = proposals
            .iter()
            .filter(|proposal| !sent.contains_key(&asked_key(&proposal.id)));
        let told = fresh.map(|proposal| Outbound::Question {
            id: proposal.id.clone(),
            body: proposed_body(proposal, self.config.web_url.as_deref(), &target),
        });
        Ok(questions.chain(told).collect())
    }

    /// The messages of apps that wait; one too old is dropped.
    async fn app_messages_due(&self) -> Result<Vec<Outbound>, ChannelError> {
        let (Some(chat_id), Some(engine)) = (self.config.private_chat, self.engine.get()) else {
            return Ok(Vec::new());
        };
        let now = instant::since_epoch_ms((self.now)()).unwrap_or(0);
        let stale = i64::try_from(STALE.as_millis()).unwrap_or(i64::MAX);
        let mut due = Vec::new();
        for message in engine.waiting_messages().map_err(unread)? {
            if now.saturating_sub(message.created_ms) > stale {
                let dropped = engine.message_came_to(message.id, Sending::Dropped);
                dropped.await.map_err(unread)?;
            } else {
                due.push(Outbound::AppMessage {
                    id: message.id,
                    body: messages::body(&message, chat_id),
                });
            }
        }
        Ok(due)
    }
}

/// The announcement of an app's proposal: it is read and answered on the web page alone.
fn proposed_body(proposal: &ProposalItem, web_url: Option<&str>, target: &Target) -> Value {
    let page = match web_url {
        Some(base) => format!("{base}/#aujourdhui"),
        None => "sur la page web de Bosco, vue Aujourd’hui.".to_owned(),
    };
    let mut body = json!({
        "chat_id": target.chat_id,
        "text": format!("{}\n\nÀ lire, puis à accepter ou refuser : {page}", proposal.summary),
        "link_preview_options": {"is_disabled": true},
    });
    if let Some(topic) = target.topic {
        body["message_thread_id"] = json!(topic);
    }
    body
}

fn unread(error: EngineError) -> ChannelError {
    ChannelError::Engine(error.to_string())
}

/// The ended tasks whose creation asked for their result, oldest first, each as the key of its
/// last attempt and its message: the answer of one done with a text, else the state it ended in.
fn asked_results(
    engine: &Engine,
    web_url: Option<&str>,
) -> Result<Vec<(String, String)>, ChannelError> {
    let mut results = Vec::new();
    let tasks = engine.asked_results(RESULT_SCAN).map_err(unread)?;
    for (task, generation) in tasks.into_iter().rev() {
        let persona = task
            .assignee
            .id
            .as_deref()
            .unwrap_or(task.assignee.kind.as_str());
        let answer = if task.state == "done" {
            engine
                .task(&task.id)
                .map_err(unread)?
                .and_then(|detail| detail.result)
                .and_then(|result| Some(result.get("answer")?.as_str()?.to_owned()))
                .filter(|answer| !answer.trim().is_empty())
        } else {
            None
        };
        let message = match answer {
            Some(answer) => result_message(persona, &task.title, &answer, &task.id, web_url),
            None => task_end_line(persona, &task.title, &task.state, &task.id, web_url),
        };
        results.push((format!("{}:{generation}", task.id), message));
    }
    Ok(results)
}

pub(super) fn task_link(base: &str, id: &str) -> String {
    format!("{base}/#taches/{}", utf8_percent_encode(id, URI_COMPONENT))
}

/// The line announcing a task that ended without an answer to show: the persona, the title and the state,
/// then where to open it — its page in the web app when `web_url` is set, the generic hint
/// otherwise.
pub(super) fn task_end_line(
    persona: &str,
    title: &str,
    state: &str,
    id: &str,
    web_url: Option<&str>,
) -> String {
    let status = match state {
        "done" => "terminée",
        "blocked" => "bloquée",
        "failure" => "échouée",
        _ => "achevée",
    };
    let head = format!("{persona} — tâche {status} : {}", clip(title, 80));
    match web_url {
        Some(base) => format!("{head} ; {}", task_link(base, id)),
        None => format!("{head} ; consultez la tâche dans l’interface web."),
    }
}

/// A task's answer as its result message shows it: control characters except line breaks
/// dropped, cut to [`RESULT_CHARS`] with [`RESULT_SUFFIX`] appended when there is more.
pub(super) fn result_answer(answer: &str) -> String {
    let cleaned: String = answer
        .chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect();
    let mut chars = cleaned.chars();
    let head: String = chars.by_ref().take(RESULT_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}{RESULT_SUFFIX}")
    } else {
        head
    }
}

/// The message carrying a task's result: who finished what, its answer, then the
/// reference to its page in the web app.
pub(super) fn result_message(
    persona: &str,
    title: &str,
    answer: &str,
    id: &str,
    web_url: Option<&str>,
) -> String {
    let reference = match web_url {
        Some(base) => task_link(base, id),
        None => format!("voir la tâche dans l'interface web ({id})"),
    };
    format!(
        "{persona} — {}\n\n{}\n\n{reference}",
        clip(title, 80),
        result_answer(answer)
    )
}
