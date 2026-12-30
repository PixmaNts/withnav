//! What apps send outside, for the host that sends it: its questions and its record.

use bosco_core::api::app::AppWaiver;

use super::{Engine, EngineError};
use crate::apps::{ActionMade, ActionState, KeptQuestion, NewAction, Start};

impl Engine {
    pub async fn keep_app_question(&self, question: KeptQuestion) -> Result<(), EngineError> {
        Ok(self
            .store
            .keep_app_question(question, self.now_ms())
            .await?)
    }

    pub fn app_questions(&self) -> Result<Vec<KeptQuestion>, EngineError> {
        Ok(self.store.app_questions(self.now_ms())?)
    }

    pub async fn settle_app_question(&self, id: &str) -> Result<(), EngineError> {
        Ok(self.store.settle_app_question(id.to_owned()).await?)
    }

    pub fn app_action(&self, app: &str, call: &str) -> Result<Option<ActionMade>, EngineError> {
        Ok(self.store.app_action(app.to_owned(), call.to_owned())?)
    }

    pub async fn start_app_action(&self, action: NewAction) -> Result<Start, EngineError> {
        Ok(self.store.start_app_action(action, self.now_ms()).await?)
    }

    pub async fn end_app_action(
        &self,
        action: NewAction,
        state: Option<ActionState>,
        status: Option<u16>,
    ) -> Result<(), EngineError> {
        Ok(self
            .store
            .end_app_action(action, state, status, self.now_ms())
            .await?)
    }

    pub fn app_waivers(&self) -> Result<Vec<AppWaiver>, EngineError> {
        Ok(self.store.app_waivers()?)
    }

    /// Takes back the owner's "do not ask again" `id`; false when there is none.
    pub async fn withdraw_app_waiver(&self, id: i64) -> Result<bool, EngineError> {
        Ok(self.store.withdraw_app_waiver(id).await?)
    }
}
