//! What extensions send outside, for the host that sends it: its questions and its record.

use assistant_api::extension::ExtensionWaiver;

use super::{Engine, EngineError};
use crate::extensions::{ActionMade, ActionState, KeptQuestion, NewAction, Start};

impl Engine {
    pub async fn keep_extension_question(&self, question: KeptQuestion) -> Result<(), EngineError> {
        Ok(self
            .store
            .keep_extension_question(question, self.now_ms())
            .await?)
    }

    pub fn extension_questions(&self) -> Result<Vec<KeptQuestion>, EngineError> {
        Ok(self.store.extension_questions(self.now_ms())?)
    }

    pub fn extension_question(&self, id: &str) -> Result<Option<KeptQuestion>, EngineError> {
        Ok(self.store.extension_question(id.to_owned())?)
    }

    pub async fn settle_extension_question(&self, id: &str) -> Result<bool, EngineError> {
        Ok(self
            .store
            .settle_extension_question(id.to_owned(), self.now_ms())
            .await?)
    }

    pub fn extension_action(
        &self,
        extension: &str,
        call: &str,
    ) -> Result<Option<ActionMade>, EngineError> {
        Ok(self
            .store
            .extension_action(extension.to_owned(), call.to_owned())?)
    }

    pub async fn start_extension_action(&self, action: NewAction) -> Result<Start, EngineError> {
        Ok(self
            .store
            .start_extension_action(action, self.now_ms())
            .await?)
    }

    pub async fn end_extension_action(
        &self,
        action: NewAction,
        state: Option<ActionState>,
        status: Option<u16>,
    ) -> Result<(), EngineError> {
        Ok(self
            .store
            .end_extension_action(action, state, status, self.now_ms())
            .await?)
    }

    pub fn extension_waivers(&self) -> Result<Vec<ExtensionWaiver>, EngineError> {
        Ok(self.store.extension_waivers()?)
    }

    /// Takes back the owner's "do not ask again" `id`; false when there is none.
    pub async fn withdraw_extension_waiver(&self, id: i64) -> Result<bool, EngineError> {
        Ok(self.store.withdraw_extension_waiver(id).await?)
    }
}
