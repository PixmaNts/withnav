//! Where the owner writes and presses: his private chat with the bot, or a topic of his forum.
//! Nothing from anyone or anywhere else is read.

use std::time::{Duration, SystemTime};

use serde_json::Value;

use super::{Inner, media};
use crate::personas::Persona;

/// The key of the private chat's thread in the state.
pub(super) const PRIVATE: &str = "private";
/// The key of the forum's General topic's thread in the state.
pub(super) const GENERAL: &str = "forum:general";
/// The id Telegram gives a forum's General topic; a message there may or may not carry it.
pub(super) const GENERAL_TOPIC: i64 = 1;

/// Where a message goes: a chat, and a forum topic in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Target {
    pub chat_id: i64,
    pub topic: Option<i64>,
}

/// A place the owner writes in, and who answers there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    /// Its thread's key in the state.
    pub key: String,
    pub persona: Persona,
    pub target: Target,
}

/// What the owner sent in one place, and when.
#[derive(Debug)]
pub(super) struct Incoming {
    pub place: Place,
    pub said: Said,
    pub sent: SystemTime,
}

#[derive(Debug)]
pub(super) enum Said {
    Text(String),
    Other(media::Item),
}

/// Whether `message` was not written there by its sender: forwarded, sent through a bot or on
/// behalf of a chat.
pub(super) fn relayed(message: &Value) -> bool {
    [
        "forward_origin",
        "forward_from",
        "forward_from_chat",
        "forward_date",
        "is_automatic_forward",
        "via_bot",
        "sender_chat",
    ]
    .iter()
    .any(|field| message.get(field).is_some())
}

impl Inner {
    /// The place `message` was written in.
    pub(super) fn place_of(&self, message: &Value) -> Option<Place> {
        let chat_id = message.pointer("/chat/id")?.as_i64()?;
        // A message carries its topic only when `is_topic_message` says it was written in one: a
        // reply written in the General topic can carry the id of the message it answers, which
        // may be any number, a declared topic's among them.
        let topic = if message["is_topic_message"] == true {
            Some(message["message_thread_id"].as_i64()?)
        } else {
            None
        };
        self.place_at(chat_id, topic)
    }

    /// Every place of the settings.
    pub(super) fn places(&self) -> impl Iterator<Item = Place> + '_ {
        let forum = self.config.forum.as_ref().map(|forum| forum.chat_id);
        let private = self.config.private_chat.map(|chat| (chat, None));
        let general = forum.map(|chat| (chat, None));
        let topics = forum
            .into_iter()
            .flat_map(|chat| self.topics.keys().map(move |topic| (chat, Some(*topic))));
        private
            .into_iter()
            .chain(general)
            .chain(topics)
            .filter_map(|(chat, topic)| self.place_at(chat, topic))
    }

    /// The private chat, or a declared topic of the forum (its General topic too).
    pub(super) fn place_at(&self, chat_id: i64, topic: Option<i64>) -> Option<Place> {
        let place = |key: String, persona: Persona, topic| Place {
            key,
            persona,
            target: Target { chat_id, topic },
        };
        if Some(chat_id) == self.config.private_chat {
            return Some(place(PRIVATE.to_owned(), Persona::Coordinator, None));
        }
        if self.config.forum.as_ref()?.chat_id != chat_id {
            return None;
        }
        Some(match topic.filter(|topic| *topic != GENERAL_TOPIC) {
            None => place(GENERAL.to_owned(), Persona::Coordinator, None),
            Some(topic) => place(
                format!("forum:topic:{topic}"),
                self.topics.get(&topic)?.clone(),
                Some(topic),
            ),
        })
    }

    /// What `update` carries, if it is the owner's own message in one of his places: a person
    /// (not a bot) writing it themselves.
    pub(super) fn incoming(&self, update: &Value) -> Option<Incoming> {
        let message = update.get("message")?;
        let from = message.get("from")?;
        let person =
            from["id"].as_i64() == Some(self.config.owner_user_id) && from["is_bot"] != true;
        // What a bot writes through his account is not his, text or not.
        if !person || message.get("via_bot").is_some() {
            return None;
        }
        let place = self.place_of(message)?;
        let said = match message.get("text") {
            // Text he did not write there himself is not his word, and is not answered.
            Some(_) if relayed(message) => return None,
            Some(text) => {
                let text = text.as_str()?.trim().to_owned();
                if text.is_empty() {
                    return None;
                }
                Said::Text(text)
            }
            None => Said::Other(media::item(message, relayed(message))?),
        };
        let sent = SystemTime::UNIX_EPOCH + Duration::from_secs(message.get("date")?.as_u64()?);
        Some(Incoming { place, said, sent })
    }

    /// Whether `chat_id` is a place the owner talks to the bot: the private chat or the forum.
    fn accepts_chat(&self, chat_id: i64) -> bool {
        self.config.private_chat == Some(chat_id)
            || self
                .config
                .forum
                .as_ref()
                .is_some_and(|forum| forum.chat_id == chat_id)
    }

    /// Whether a `callback_query` comes from the configured owner, a person (never a bot), in a
    /// chat the owner answers in. Anything else is ignored without touching a question.
    pub(super) fn callback_is_owners(&self, callback: &Value) -> bool {
        let Some(from) = callback.get("from") else {
            return false;
        };
        let owner =
            from["id"].as_i64() == Some(self.config.owner_user_id) && from["is_bot"] != true;
        owner
            && callback
                .pointer("/message/chat/id")
                .and_then(Value::as_i64)
                .is_some_and(|chat_id| self.accepts_chat(chat_id))
    }

    /// Whether the configuration still has the place `chat_id`, `topic`.
    pub(super) fn declared(&self, chat_id: i64, topic: Option<i64>) -> bool {
        let private = self.config.private_chat == Some(chat_id) && topic.is_none();
        let forum = self.config.forum.as_ref().map(|forum| forum.chat_id) == Some(chat_id)
            && topic.is_none_or(|topic| self.topics.contains_key(&topic));
        private || forum
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::telegram::tests::test_inner;

    #[test]
    fn only_the_owners_callbacks_in_an_expected_chat_are_handled() {
        let inner = test_inner("unused".into());
        let callback = |from: i64, chat: i64, bot: bool| json!({"id": "q", "from": {"id": from, "is_bot": bot}, "message": {"chat": {"id": chat}}});
        assert!(inner.callback_is_owners(&callback(7, 7, false)));
        assert!(!inner.callback_is_owners(&callback(8, 7, false)));
        assert!(!inner.callback_is_owners(&callback(7, 8, false)));
        assert!(!inner.callback_is_owners(&callback(7, 7, true)));
        assert!(!inner.callback_is_owners(&json!({"from": {"id": 7}})));
    }
}
