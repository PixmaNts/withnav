//! What Bosco sends the owner on its own: the result of a task whose creation asked for it, a
//! question that waits for him (a workflow's, an outside agent's), an app he is proposed and what
//! an app he let write to him says. Each leaves as soon as it is due and at most once:
//! [`Inner::send_once`] is the only way out.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bosco_core::api::web::ProposalItem;
use bosco_core::display;
use bosco_core::time::instant;
use bosco_engine::{Engine, EngineError, Outgoing, Sending};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Value, json};

use super::bot::nothing_left;
use super::place::Target;
use super::question::Reply;
use super::run_questions::{format_ask, pending_asks};
use super::state::asked_key;
use super::{ChannelError, Inner, TOKEN_SECRET, clip};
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
        self.send_all(self.results_due().await).await;
        self.send_all(self.questions_due().await).await;
        self.send_all(self.app_messages_due().await).await;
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
            Outbound::Question { id, .. } => {
                self.update_state(|state| state.asked.insert(asked_key(id), None).is_none())
            }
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
        let nothing_left = nothing_left(sent);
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
            _ => Ok(()),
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
        let ids = questions.iter().map(|question| &question.id);
        let ids = ids.chain(proposals.iter().map(|proposal| &proposal.id));
        let pending: HashSet<String> = ids.map(|id| asked_key(id)).collect();
        let sent = self.update_state(|state| {
            state
                .asked
                .retain(|key, _| !key.starts_with("ask:") || pending.contains(key));
            state.asked.clone()
        })?;
        let fresh = questions
            .iter()
            .filter(|question| !sent.contains_key(&asked_key(&question.id)))
            .map(|question| Outbound::Question {
                id: question.id.clone(),
                body: format_ask(question, self.zone()).body(&target),
            });
        let told = proposals
            .iter()
            .filter(|proposal| !sent.contains_key(&asked_key(&proposal.id)))
            .map(|proposal| Outbound::Question {
                id: proposal.id.clone(),
                body: proposed_body(proposal, self.config.web_url.as_deref(), &target),
            });
        Ok(fresh.chain(told).collect())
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
                    body: app_body(&message, chat_id),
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
    let text = format!(
        "{}\n\nÀ lire, puis à accepter ou refuser : {page}",
        proposal.summary
    );
    super::bot::message_body(target, &text)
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
        let assignee = &task.assignee;
        let kind = assignee.kind.as_str();
        let persona = assignee.id.as_deref().unwrap_or(kind);
        let answer = match task.state.as_str() {
            "done" => {
                let detail = engine.task(&task.id).map_err(unread)?;
                let answer = detail
                    .and_then(|detail| detail.result)
                    .and_then(|result| Some(result.get("answer")?.as_str()?.to_owned()));
                answer.filter(|answer| !answer.trim().is_empty())
            }
            _ => None,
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

/// The start of the `callback_data` of « Ne plus recevoir ».
pub(super) const SILENCE: &str = "mute:";

/// Whether a message of an app reaches Telegram from the home of `config_dir`, and nothing
/// else of its settings.
pub(crate) fn reaches_him(config_dir: &Path) -> bool {
    let set = super::config(config_dir)
        .ok()
        .flatten()
        .is_some_and(|config| config.enabled && config.private_chat.is_some());
    let token = || {
        matches!(super::outer_token(), Ok(Some(_)))
            || matches!(crate::secrets::get(config_dir, TOKEN_SECRET), Ok(Some(_)))
    };
    set && token()
}

/// The most characters of an app's title in Bosco's own line.
const FROM: usize = 30;

/// The title as Bosco's line names it: one short line, with what shows nothing and the quotation
/// marks written out, so that a title written by a model cannot close them and speak as Bosco.
fn named(title: &str) -> String {
    let line = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let short: String = line.chars().take(FROM).collect();
    let mut out = display::exact(&short);
    for mark in ['«', '»', '"', '“', '”'] {
        out = out.replace(mark, &format!("⟨U+{:04X}⟩", u32::from(mark)));
    }
    if short.len() < line.len() {
        out.push('…');
    }
    out
}

/// Bosco's words, then the app's in a block where Telegram makes no address, command or
/// mention pressable: nothing of it can pass for a sentence, a question or a button of Bosco.
fn app_body(message: &Outgoing, chat_id: i64) -> Value {
    let from = named(&message.app_title);
    let opening = "Message de l’app « ";
    let head = format!("{opening}{from} » :\n");
    let quoted = format!(
        "{}\n{}",
        display::visible(&message.title),
        display::visible(&message.text)
    );
    let text = format!("{head}{quoted}");
    let units = |text: &str| text.encode_utf16().count();
    let mut body = super::bot::message_body(
        &Target {
            chat_id,
            topic: None,
        },
        &text,
    );
    body["entities"] = json!([
        {"type": "code", "offset": units(opening), "length": units(&from)},
        {"type": "pre", "offset": units(&head), "length": units(&quoted)},
    ]);
    body["reply_markup"] = json!({"inline_keyboard": [[{
        "text": "Ne plus recevoir ses messages",
        "callback_data": format!("{SILENCE}{}", message.app),
    }]]});
    body
}

impl Inner {
    /// « Ne plus recevoir »: the trigger goes on, its messages stop.
    pub(super) async fn silence(&self, app: &str) -> Result<Reply, ChannelError> {
        let Some(engine) = self.engine.get().cloned() else {
            return Ok(Reply::Toast(None));
        };
        engine.silence_app(app, true).await.map_err(unread)?;
        Ok(Reply::Cleared(Some(
            "C’est noté. Sa page permet de les recevoir de nouveau.".into(),
        )))
    }
}

/// A channel on `engine` and the fake Bot API at `api`.
#[cfg(test)]
pub(crate) mod tests {
    use std::time::SystemTime;

    use serde_json::json;

    use super::*;

    /// A channel on `engine` and the fake Bot API at `api`.
    pub(crate) async fn test_channel(
        engine: bosco_engine::Engine,
        api: &str,
        state: std::path::PathBuf,
        now: std::sync::Arc<dyn Fn() -> SystemTime + Send + Sync>,
    ) -> Box<dyn Fn() -> std::pin::Pin<Box<dyn Future<Output = ()>>>> {
        let mut inner = super::super::tests::test_inner(state);
        inner.api = api.to_owned();
        inner.engine = std::sync::OnceLock::from(engine);
        inner.now = now;
        let inner = std::sync::Arc::new(inner);
        Box::new(move || {
            let inner = std::sync::Arc::clone(&inner);
            Box::pin(async move { inner.send_due().await })
        })
    }

    /// « Ne plus recevoir » pressed under a message of `app`.
    pub(crate) async fn test_press_silence(engine: &bosco_engine::Engine, app: &str) {
        let server = wiremock::MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let mut inner = super::super::tests::test_inner(dir.path().join("state.json"));
        inner.api = server.uri();
        inner.engine = std::sync::OnceLock::from(engine.clone());
        let inner = std::sync::Arc::new(inner);
        let callback = json!({"id": "q", "from": {"id": 7}, "message": {"chat": {"id": 7}, "message_id": 1}, "data": format!("{SILENCE}{app}")});
        inner.handle_callback(&callback).await.unwrap();
    }
}
