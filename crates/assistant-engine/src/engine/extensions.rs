//! Extensions through the engine's own cards: a version is proposed with one card, the owner's
//! answer to it (page or Telegram, [`Engine::answer_card`]) puts exactly that version in service,
//! and the host's data follows in the same answer.

use std::sync::Arc;

use assistant_api::extension::ExtensionVersion;

use super::definitions::render;
use super::{Engine, EngineError, fresh_id};
use crate::extensions::{ActiveExtension, KnownExtension, NewExtension, ProposedExtension};
use crate::ports::extensions::{ExtensionHost, Prepared};
use crate::store::extensions::ProposalIds;
use assistant_api::web::{CardItem, Diagnostic};

impl Engine {
    /// Give the host's side of extensions. Until then no extension can be approved.
    pub fn set_extensions(&self, host: Arc<dyn ExtensionHost>) {
        *self.extensions.write().unwrap_or_else(|e| e.into_inner()) = Some(host);
    }

    /// Propose a version with its card and number, or say why none was made. A pending card of
    /// the same extension is replaced by this one.
    pub async fn propose_extension(
        &self,
        proposed: NewExtension,
    ) -> Result<Result<(Box<CardItem>, i64), Vec<Diagnostic>>, EngineError> {
        let now = self.clock.now();
        let ids = ProposalIds {
            change_id: fresh_id("change", now),
            card_id: fresh_id("card", now),
        };
        let done = self
            .store
            .propose_extension(proposed, ids, self.clock.clone())
            .await?;
        Ok(done.map(|(record, version)| (Box::new(render(*record)), version)))
    }

    /// What the card `card_id` proposes; `None` when it is not an extension's, or when what it
    /// shows is no longer what it was made of.
    pub fn proposed_extension(
        &self,
        card_id: &str,
    ) -> Result<Option<ProposedExtension>, EngineError> {
        Ok(self.store.proposed_extension(card_id.to_owned())?)
    }

    pub fn known_extensions(&self) -> Result<Vec<KnownExtension>, EngineError> {
        Ok(self.store.known_extensions(self.now_ms())?)
    }

    pub fn active_extension(&self, id: &str) -> Result<Option<ActiveExtension>, EngineError> {
        Ok(self.store.active_extension(id.to_owned())?)
    }

    /// The version of `id` the owner last approved, a removal included; `None` when he never
    /// approved one.
    pub fn approved_extension(&self, id: &str) -> Result<Option<i64>, EngineError> {
        Ok(self.store.approved_extension(id.to_owned())?)
    }

    /// The tool calls begun whose result is not recorded: what a host keeps to answer them once.
    pub fn unsettled_tool_calls(&self) -> Result<Vec<String>, EngineError> {
        Ok(self.store.unsettled_tool_calls()?)
    }

    /// The steps of workflows in service that call the extension `id`.
    pub fn extension_callers(
        &self,
        id: &str,
    ) -> Result<Vec<(String, serde_json::Value)>, EngineError> {
        Ok(self.store.extension_callers(id.to_owned())?)
    }

    pub fn extension_version(
        &self,
        id: &str,
        version: i64,
    ) -> Result<Option<ActiveExtension>, EngineError> {
        Ok(self.store.extension_version(id.to_owned(), version)?)
    }

    pub fn extension_versions(&self, id: &str) -> Result<Vec<ExtensionVersion>, EngineError> {
        Ok(self.store.extension_versions(id.to_owned())?)
    }

    /// Suspend version `version` of `id` with the reason the owner reads.
    pub async fn suspend_extension(
        &self,
        id: &str,
        version: i64,
        reason: &str,
    ) -> Result<bool, EngineError> {
        let marked =
            self.store
                .mark_extension(id.to_owned(), version, Some(reason.to_owned()), None);
        Ok(marked.await?)
    }

    /// Version `version` of `id` is in service, its tests passed with the build `checked_with`.
    pub async fn trust_extension(
        &self,
        id: &str,
        version: i64,
        checked_with: &str,
    ) -> Result<bool, EngineError> {
        let marked =
            self.store
                .mark_extension(id.to_owned(), version, None, Some(checked_with.to_owned()));
        Ok(marked.await?)
    }

    /// The host's data made ready when this answer approves an extension; `Ok(None)` for every
    /// other answer. The error is why the data cannot follow.
    pub(super) async fn prepare_extension(
        &self,
        card_id: &str,
        binding: &str,
        option: &str,
    ) -> Result<Result<Option<Box<dyn Prepared>>, String>, EngineError> {
        let approval = self.store.extension_approval(
            card_id.to_owned(),
            binding.to_owned(),
            option.to_owned(),
        )?;
        let Some(approval) = approval else {
            return Ok(Ok(None));
        };
        let host = self
            .extensions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(host) = host else {
            return Ok(Err("Bosco ne fait pas tourner d’extension ici.".to_owned()));
        };
        Ok(host.prepare(approval).await.map(Some))
    }
}

#[cfg(test)]
mod tests;
