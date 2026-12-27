//! The questions of an outside agent, answered by buttons in the owner's private chat; the page
//! may answer them too, and the card is then rewritten with what became of it. The agent's work
//! waits in this process, so its card is kept in memory: after a restart a press finds none.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::engine_cards::deadline_text;
use super::place::Target;
use super::{ChannelError, Inner, card};
use crate::agent_asks::{Asks, Untold};

/// `agent:<question id>:<o|r>`, 34 bytes, under Telegram's 64.
pub(super) const PREFIX: &str = "agent:";

const GONE: &str = "Cette demande n’attend plus (déjà réglée, remplacée, ou Bosco a redémarré) : \
    rien n’est exécuté.";
const NOT_YET: &str = "La demande n’est pas encore prête : réessayez.";
const NOT_HERE: &str = "Ce bouton ne répond pas à cette demande : rien n’est exécuté.";

/// What he pressed, with what answering the press needs.
pub(super) struct Press {
    allow: bool,
    query: String,
    message: Value,
    /// The channel that received the press: the one that sent the card may have been replaced.
    channel: Arc<Inner>,
    /// Dropped once the press is dealt with, which the job that received it waits for.
    _done: oneshot::Sender<()>,
}

/// One card whose buttons wait.
pub(super) struct Open {
    /// The bot and chat it was put to.
    bot: String,
    chat: i64,
    message: Option<i64>,
    approving: bool,
    answer: oneshot::Sender<Press>,
}

pub(super) type Cards = Arc<Mutex<HashMap<String, Open>>>;

impl Inner {
    /// The bot the token is for: the digits before `:`, never the secret.
    fn bot(&self) -> String {
        self.token.split(':').next().unwrap_or_default().to_owned()
    }

    /// Whether the settings still give the card's place, to the same bot.
    fn still_placed(&self, open: &Open) -> bool {
        self.config.private_chat == Some(open.chat) && open.bot == self.bot()
    }

    pub(super) fn drop_moved_cards(&self) {
        let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
        cards.retain(|_, open| self.still_placed(open));
    }

    /// Puts an agent's question before him, then follows his press.
    pub(super) async fn ask_agent_question(
        self: &Arc<Self>,
        untold: Untold,
    ) -> Result<(), ChannelError> {
        let (Some(chat), Some(host)) = (self.config.private_chat, self.host.upgrade()) else {
            return Ok(());
        };
        let card = card::agent_card(&untold, &deadline_text(&untold.ask.expires_at, self.zone()));
        let target = Target {
            chat_id: chat,
            topic: None,
        };
        let (answer, pressed) = oneshot::channel();
        // Known before it is shown: a press may come before the send returns.
        self.cards.lock().unwrap_or_else(|e| e.into_inner()).insert(
            card.id.clone(),
            Open {
                bot: self.bot(),
                chat,
                message: None,
                approving: card.approving,
                answer,
            },
        );
        let sent = self.send_message(&card.body(PREFIX, &target)).await;
        let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
        let message = match sent {
            Ok(sent) => sent["message_id"].as_i64(),
            Err(error) => {
                cards.remove(&card.id);
                return Err(error);
            }
        };
        if let Some(open) = cards.get_mut(&card.id) {
            open.message = message;
        }
        drop(cards);
        let message = message.map(|sent| {
            json!({"message_id": sent, "chat": {"id": chat}, "text": card.text,
                   "entities": card.entities()})
        });
        let asks = Arc::clone(&host.agent_runs.asks);
        tokio::spawn(Arc::clone(self).follow_agent_ask(asks, untold, pressed, message));
        Ok(())
    }

    /// The owner's press `<question id>:<o|r>` on `message`. Only a button the card holds,
    /// pressed on that card, takes it; the first one does.
    pub(super) async fn press_agent_card(
        self: &Arc<Self>,
        data: &str,
        query: &str,
        message: &Value,
    ) {
        let (id, choice) = data.rsplit_once(':').unwrap_or((data, ""));
        let taken = {
            let mut cards = self.cards.lock().unwrap_or_else(|e| e.into_inner());
            // Settings saved since may have given the place away, under a card put meanwhile.
            cards.retain(|_, open| self.still_placed(open));
            let fits = cards.get(id).map(|open| {
                let here = message.pointer("/chat/id").and_then(Value::as_i64) == Some(open.chat);
                // Until the send returns, nothing says which message the card is.
                let Some(sent) = open.message else {
                    return Err(if here { NOT_YET } else { NOT_HERE });
                };
                let here = here && message["message_id"].as_i64() == Some(sent);
                match choice {
                    "o" if here && open.approving => Ok(true),
                    "r" if here => Ok(false),
                    _ => Err(NOT_HERE),
                }
            });
            match fits {
                Some(Ok(allow)) => Ok(cards.remove(id).map(|open| (open, allow))),
                Some(Err(why)) => Err(why),
                None => Ok(None),
            }
        };
        match taken {
            Ok(Some((open, allow))) => {
                let (done, dealt) = oneshot::channel();
                let press = Press {
                    allow,
                    query: query.to_owned(),
                    message: message.clone(),
                    channel: Arc::clone(self),
                    _done: done,
                };
                // Nothing waits for it any more: as for a card that is gone.
                match open.answer.send(press) {
                    Ok(()) => {
                        let _ = dealt.await;
                    }
                    Err(_) => self.gone(GONE, query, message).await,
                }
            }
            Ok(None) => self.gone(GONE, query, message).await,
            Err(why) => self.answer_callback(query, Some(why)).await,
        }
    }

    /// Takes his press on an agent's card, or rewrites the card once the question is settled
    /// without one: on the page, by its deadline, or withdrawn.
    async fn follow_agent_ask(
        self: Arc<Self>,
        asks: Arc<Asks>,
        untold: Untold,
        mut pressed: oneshot::Receiver<Press>,
        message: Option<Value>,
    ) {
        let mut settled = untold.settled;
        let press = tokio::select! {
            biased;
            press = &mut pressed => press.ok(),
            how = async { settled.wait_for(Option::is_some).await.ok().and_then(|how| *how) } => {
                let taken = self
                    .cards
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&untold.ask.id)
                    .is_none();
                if taken {
                    // A press took the card first: it is answered below.
                    pressed.await.ok()
                } else {
                    if let (Some(message), Some(how)) = (message, how) {
                        self.settle(&message, how.words()).await;
                    }
                    return;
                }
            }
        };
        // The card was dropped unanswered: the settings moved its place. Another is sent
        // while the question waits.
        let Some(press) = press else {
            return asks.send_again(&untold.ask.id);
        };
        let said = match asks.answer(&untold.ask.id, &untold.ask.task_id, press.allow) {
            Ok(how) => how.words().to_owned(),
            Err(refused) => refused.words(),
        };
        let channel = Arc::clone(&press.channel);
        channel.answer_callback(&press.query, Some(&said)).await;
        channel.settle(&press.message, &said).await;
    }
}
