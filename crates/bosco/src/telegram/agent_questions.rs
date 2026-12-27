//! The questions of an outside agent, answered by buttons in the owner's private chat. The
//! question is `agent_asks.rs`'s, which the page answers too: a press goes to it, and the question is
//! rewritten with what became of it, however it was settled.

use std::sync::Arc;

use serde_json::{Value, json};

use super::place::Target;
use super::run_questions::deadline_text;
use super::{ChannelError, Inner, phone_question};
use crate::agent_asks::{NotAnswered, Untold};

/// `agent:<question id>:<o|r>`, 34 bytes, under Telegram's 64.
pub(super) const PREFIX: &str = "agent:";

impl Inner {
    /// Puts an agent's question before him, and rewrites the question once it is settled.
    pub(super) async fn ask_agent_question(
        self: &Arc<Self>,
        untold: Untold,
    ) -> Result<(), ChannelError> {
        let Some(chat_id) = self.config.private_chat else {
            return Ok(());
        };
        let question = phone_question::agent_question(
            &untold,
            &deadline_text(&untold.ask.expires_at, self.zone()),
        );
        let target = Target {
            chat_id,
            topic: None,
        };
        let sent = self.send_message(&question.body(PREFIX, &target)).await?;
        let message = json!({"message_id": sent["message_id"], "chat": {"id": chat_id},
                             "text": question.text, "entities": question.entities()});
        let this = Arc::clone(self);
        let mut settled = untold.settled;
        tokio::spawn(async move {
            let how = settled.wait_for(Option::is_some).await;
            if let Some(how) = how.ok().and_then(|how| *how) {
                this.settle(&message, how.words()).await;
            }
        });
        Ok(())
    }

    /// The owner's press `<question id>:<o|r>`: the first answer of the question counts.
    pub(super) async fn press_agent_question(&self, data: &str, query: &str, message: &Value) {
        let (id, choice) = data.rsplit_once(':').unwrap_or((data, ""));
        let Some(host) = self.host.upgrade() else {
            return;
        };
        match host.agent_runs.asks.answer(id, Some(choice == "o")) {
            Ok(how) => self.answer_callback(query, Some(how.words())).await,
            Err(refused @ NotAnswered::Gone(_)) => {
                self.gone(&refused.words(), query, message).await;
            }
            Err(refused) => self.answer_callback(query, Some(&refused.words())).await,
        }
    }
}
