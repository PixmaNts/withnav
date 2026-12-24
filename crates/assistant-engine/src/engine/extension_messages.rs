//! What rendez-vous tell the owner, for the host that posts them and the channel that sends them.

use assistant_api::web::NoticeItem;

use super::timers::millis;
use super::{Engine, EngineError};
use crate::store::{Outgoing, Posted, Sending};

impl Engine {
    pub async fn post_message(&self, message: Posted) -> Result<(), EngineError> {
        let now = millis(self.clock.now());
        Ok(self.store.post_message(message, now).await?)
    }

    pub fn waiting_messages(&self) -> Result<Vec<Outgoing>, EngineError> {
        Ok(self.store.waiting_messages()?)
    }

    pub fn messages_sent(&self, extension: &str, since_ms: i64) -> Result<usize, EngineError> {
        Ok(self.store.messages_sent(extension, since_ms)?)
    }

    pub async fn claim_message(&self, id: i64, now_ms: i64) -> Result<bool, EngineError> {
        Ok(self.store.claim_message(id, now_ms).await?)
    }

    pub fn may_still_leave(&self, id: i64) -> Result<bool, EngineError> {
        Ok(self.store.may_still_leave(id)?)
    }

    pub async fn message_came_to(&self, id: i64, came: Sending) -> Result<(), EngineError> {
        Ok(self.store.message_came_to(id, came).await?)
    }

    pub async fn silence_extension(&self, id: &str, silenced: bool) -> Result<(), EngineError> {
        Ok(self
            .store
            .silence_extension(id.to_owned(), silenced)
            .await?)
    }

    pub fn silenced(&self, id: &str) -> Result<bool, EngineError> {
        Ok(self.store.silenced(id)?)
    }

    /// Whether the last message of this rendez-vous may not have reached Telegram.
    pub fn message_not_sent(&self, id: &str, meeting: &str) -> Result<bool, EngineError> {
        Ok(self.store.message_not_sent(id, meeting)?)
    }

    pub(super) fn message_notices(
        &self,
        unread_only: bool,
    ) -> Result<Vec<NoticeItem>, EngineError> {
        Ok(self.store.message_notices(unread_only)?)
    }

    /// Marks message `id` read, as a reminder's notice is.
    pub async fn acknowledge_message(&self, id: i64) -> Result<Option<NoticeItem>, EngineError> {
        let now = millis(self.clock.now());
        Ok(self.store.acknowledge_message(id, now).await?)
    }
}
