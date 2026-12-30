//! Replaying a stored session, cancelling a prompt, and finding the server again.

use std::collections::HashSet;

use futures_util::StreamExt;
use serde_json::json;
use tokio_util::sync::CancellationToken;
use withnav_client::stream::{StreamEvent, subscribe};

use super::{Question, REPLAY_WAIT, Session};
use crate::app::acp::Fault;

impl Session {
    /// Reads the stored events up to the ledger's last one, showing them only for
    /// `session/load`, and keeps the questions the ledger still holds open. A silence or a
    /// broken stream before that point fails the opening: nothing is guessed.
    pub(super) async fn replay(&mut self, show: bool) -> Result<(), Fault> {
        let ledger = self
            .client
            .ledger(&self.id)
            .await
            .map_err(|error| Fault::internal(format!("the history cannot be read: {error}")))?;
        (self.show, self.replaying) = (show, true);
        // One deadline for all of it: a stream that keeps reconnecting is not silent.
        let deadline = tokio::time::Instant::now() + REPLAY_WAIT;
        while self.last_seq < ledger.through_seq {
            match tokio::time::timeout_at(deadline, self.events.next()).await {
                Ok(Some(StreamEvent::Envelope(event))) => {
                    self.event(event);
                    self.flush().await;
                }
                Ok(Some(StreamEvent::Connected | StreamEvent::Reconnecting)) => {}
                _ => {
                    (self.show, self.replaying) = (true, false);
                    return Err(Fault::internal("the history could not be replayed whole"));
                }
            }
        }
        (self.show, self.replaying) = (true, false);
        let open: HashSet<&str> = ledger.open_questions.iter().map(|q| &*q.id).collect();
        self.questions.retain(|(_, question)| match question {
            Question::Permission { request_id, .. } => open.contains(request_id.as_str()),
            Question::Ask(ask) => ask["question_call_id"]
                .as_str()
                .is_some_and(|id| open.contains(id)),
        });
        Ok(())
    }

    /// Cancels the work of this connection's prompt, and only that: nav says what became of it.
    pub(super) async fn cancel_prompt(&mut self) {
        let Some(command) = self.prompt.as_ref().map(|p| p.command_id.clone()) else {
            return;
        };
        let outcome = self.client.cancel_turn(&self.id, &command).await;
        match (outcome.as_deref(), &mut self.prompt) {
            (Ok("cancelled"), Some(prompt)) => {
                prompt.cancelled = true;
                self.drop_questions();
            }
            (Ok("withdrawn"), Some(prompt)) => {
                prompt.cancelled = true;
                self.finish("cancelled");
            }
            (Ok("shared"), _) => self.say(
                "Not cancelled: your message already started, in one turn with another \
                 client's message.\n",
            ),
            (Err(error), _) => {
                tracing::warn!(%error, "cancel");
                self.say(&format!("Not cancelled: {error}\n"));
            }
            _ => {}
        }
    }

    /// The stream is over: what waited here is given up, and said to be unknown.
    pub(super) fn lose(&mut self, why: &str) {
        self.drop_questions();
        self.turn_error = Some(format!(
            "{why}: whether this prompt ran to its end is unknown; load the session to see"
        ));
        self.finish("end_turn");
        self.lost = true;
        self.running = false;
        self.cancel.cancel();
        self.events = Box::pin(futures_util::stream::pending());
    }

    /// Joins the server again after the last stored event seen (a restarted one numbers its
    /// events below the live-only ones), and shows what happened meanwhile.
    pub(super) async fn reopen(&mut self) -> Result<(), Fault> {
        self.client = self.adapter.client().await?;
        let workspace = self.workspace.to_string_lossy().into_owned();
        self.client
            .resume(&workspace, &self.id)
            .await
            .map_err(Fault::server)?;
        self.last_seq = self.stored_seq;
        self.cancel = CancellationToken::new();
        self.events = subscribe(
            self.client.clone(),
            self.id.clone(),
            self.last_seq,
            self.cancel.clone(),
        );
        self.replay(true).await?;
        self.lost = false;
        for index in (0..self.questions.len()).rev() {
            self.ask(index);
        }
        self.publish_options().await;
        Ok(())
    }

    pub(super) async fn publish_options(&mut self) {
        if let Ok(options) = self.config_options().await {
            self.update(json!({
                "sessionUpdate": "config_option_update",
                "configOptions": options,
            }));
        }
    }
}
