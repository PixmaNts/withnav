//! Extensions as proposals: a version is proposed with the others, and the owner's answer puts
//! exactly that version in service, the host's data following it.

use crate::ids::fresh_id;
use std::sync::Arc;

use assistant_api::extension::ExtensionVersion;

use super::{Engine, EngineError};
use crate::extensions::{ActiveExtension, KnownExtension, NewExtension, ProposedExtension};
use crate::ports::extensions::ExtensionHost;

impl Engine {
    /// Give the host's side of extensions. Until then no extension can be approved.
    pub fn set_extensions(&self, host: Arc<dyn ExtensionHost>) {
        *self.extensions.write().unwrap_or_else(|e| e.into_inner()) = Some(host);
    }

    /// Keeps a version with its number and its proposal, in place of the open one of the same
    /// extension; returns the proposal's id and the version.
    pub async fn propose_extension(
        &self,
        proposed: NewExtension,
    ) -> Result<(String, i64), EngineError> {
        let id = fresh_id("proposal", self.clock.now());
        Ok(self
            .store
            .propose_extension(proposed, id, self.clock.clone())
            .await?)
    }

    /// What the proposal `id` offers; `None` when it is not an app's, or when its version is no
    /// longer what it was made of.
    pub fn proposed_extension(&self, id: &str) -> Result<Option<ProposedExtension>, EngineError> {
        Ok(self.store.proposed_extension(id.to_owned())?)
    }

    /// Answers the open proposal `id` with `choice`, one of its options: the host's data is made
    /// ready, the version put in service in one transaction, then the data put in place.
    /// `compared` is the digest of what the owner read of the change to his data. The error is
    /// what he reads; the proposal then stays open.
    pub async fn accept_extension(
        &self,
        id: &str,
        choice: &str,
        compared: Option<String>,
    ) -> Result<Result<(), String>, EngineError> {
        const MOVED: &str = "Cette proposition ne peut plus être acceptée : relisez-la.";
        let approval = self
            .store
            .extension_approval(id.to_owned(), choice.to_owned())?;
        let Some(mut approval) = approval else {
            return Ok(Err(MOVED.to_owned()));
        };
        approval.compared = compared;
        let host = self
            .extensions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(host) = host else {
            return Ok(Err("Bosco ne fait pas tourner d’extension ici.".to_owned()));
        };
        let prepared = match host.prepare(approval).await {
            Ok(prepared) => prepared,
            Err(why) => return Ok(Err(why)),
        };
        let (store, clock) = (self.store.clone(), self.clock.clone());
        let (id, choice) = (id.to_owned(), choice.to_owned());
        // On its own: the page that asked may go away at any moment, and the data must then still
        // follow the answer that was recorded.
        let accepted = tokio::spawn(async move {
            let accepted = store.accept_extension(id, choice, clock).await?;
            if accepted {
                prepared.commit();
            }
            Ok::<_, EngineError>(accepted)
        })
        .await
        .map_err(|_| EngineError::Store("the answer stopped before its end".into()))??;
        // A rendez-vous may be due before the worker expects it.
        self.clocks.notify_one();
        self.crons.notify_one();
        Ok(accepted.then_some(()).ok_or_else(|| MOVED.to_owned()))
    }

    /// The removed extensions, each with whether the owner had its data erased.
    pub fn removed_extensions(&self) -> Result<Vec<(String, bool)>, EngineError> {
        Ok(self.store.removed_extensions()?)
    }

    pub fn known_extensions(&self) -> Result<Vec<KnownExtension>, EngineError> {
        Ok(self.store.known_extensions()?)
    }

    pub fn active_extension(&self, id: &str) -> Result<Option<ActiveExtension>, EngineError> {
        Ok(self.store.active_extension(id.to_owned())?)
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
}

#[cfg(test)]
mod tests;
