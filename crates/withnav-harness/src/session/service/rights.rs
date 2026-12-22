//! The allow rules a host's sessions have been granted, for the host's owner to read and take
//! back. A session reads the rules at every call, from the same database, so a withdrawal applies
//! at its next call without a restart. Nothing here adds or widens a rule.

use std::collections::HashMap;

use super::{ServerError, Service};
use crate::permission::rules::{Grant, Withdrawal};
use crate::permission::store::{Error, PermissionStore};

impl Service {
    /// The allow rules in effect for this service's sessions.
    pub async fn permission_grants(&self) -> Result<Vec<Grant>, ServerError> {
        self.rules_database(PermissionStore::grants).await
    }

    /// For each of `actions`, the ids of the rules in effect whose action pattern matches it.
    pub async fn permission_rules_matching(
        &self,
        actions: Vec<String>,
    ) -> Result<HashMap<String, Vec<i64>>, ServerError> {
        self.rules_database(move |store| {
            actions
                .into_iter()
                .map(|action| {
                    let ids = store.rules_matching_action(&action)?;
                    Ok((action, ids))
                })
                .collect()
        })
        .await
    }

    /// Revokes the allow rule `id`.
    pub async fn withdraw_permission_grant(&self, id: i64) -> Result<Withdrawal, ServerError> {
        self.rules_database(move |store| store.withdraw(id)).await
    }

    /// Opened on the blocking pool, as each session opens it: the database may wait on another
    /// connection's write for its busy timeout.
    async fn rules_database<T: Send + 'static>(
        &self,
        work: impl FnOnce(&PermissionStore) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, ServerError> {
        let data_dir = self.config.data_dir.clone();
        tokio::task::spawn_blocking(move || work(&PermissionStore::open(&data_dir)?))
            .await
            .map_err(|error| ServerError::History(format!("permission task failed: {error}")))?
            .map_err(|error| ServerError::History(format!("permission rules: {error}")))
    }
}
