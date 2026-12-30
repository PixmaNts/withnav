//! What the owner changes of Bosco, saved in one place: by Administration's routes and by his
//! acceptance of a proposal, with what takes each change into effect.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use bosco_core::api::admin::{
    AdminAutomaticBackupsWrite, AdminConversationSettings, AdminConversationWrite, AdminRetention,
    AdminRetentionWrite, AdminSettings, AdminTimeZoneWrite,
};
use bosco_engine::{Engine, RetentionSaved};

use crate::acp_agents::{self, Agents, Tries};
use crate::persona_host::HostCore;
use crate::settings::{self, NotSaved};

#[derive(Clone)]
pub(crate) struct Administration {
    pub(crate) engine: Engine,
    pub(crate) config_dir: PathBuf,
    /// Serialises writes so two saves cannot both read one revision.
    pub(crate) lock: Arc<tokio::sync::Mutex<()>>,
    /// The personas served, when the host has conversations.
    pub(crate) personas: Option<Arc<HostCore>>,
    /// The tries of outside agents.
    pub(crate) tries: Arc<Tries>,
}

impl Administration {
    pub(crate) async fn settings(
        &self,
        request: &AdminSettings,
    ) -> Result<AdminSettings, NotSaved> {
        let _guard = self.lock.lock().await;
        let saved = settings::write(&self.config_dir, request)?;
        self.engine.notify_board_changed();
        Ok(saved)
    }

    pub(crate) async fn time_zone(&self, request: &AdminTimeZoneWrite) -> Result<(), NotSaved> {
        let _guard = self.lock.lock().await;
        let zone = settings::write_time_zone(&self.config_dir, request)?;
        self.engine.set_owner_zone(zone).await.map_err(|error| {
            format!("applying the time zone failed; it applies at next start: {error}")
        })?;
        Ok(())
    }

    pub(crate) async fn conversations(
        &self,
        request: AdminConversationWrite,
    ) -> Result<AdminConversationSettings, NotSaved> {
        let config_dir = self.config_dir.clone();
        // Off the runtime: the file's lock may be held by another process.
        let saved = tokio::task::spawn_blocking(move || {
            settings::write_conversations(&config_dir, &request)
        })
        .await
        .map_err(|error| error.to_string())??;
        if let Some(host) = &self.personas {
            // Open conversations take it up at their next message.
            let edits = host.edits.lock().await;
            host.put_all_in_service(edits).await;
        }
        Ok(saved)
    }

    pub(crate) async fn retention(
        &self,
        request: &AdminRetentionWrite,
    ) -> Result<AdminRetention, NotSaved> {
        let saved = self.engine.save_retention(request).await;
        match saved.map_err(|error| error.to_string())? {
            RetentionSaved::Applied(retention) => Ok(retention),
            RetentionSaved::Stale(now) => Err(NotSaved::Stale(now.revision.to_string())),
            RetentionSaved::Unconfirmed(runs) => Err(NotSaved::WouldErase(runs)),
            RetentionSaved::Refused(errors) => Err(NotSaved::Refused(errors)),
        }
    }

    pub(crate) async fn backups(
        &self,
        request: &AdminAutomaticBackupsWrite,
    ) -> Result<(), NotSaved> {
        let _guard = self.lock.lock().await;
        settings::write_backups(&self.config_dir, request)
    }

    /// Saves `change` of the outside agents, see [`acp_agents::write`].
    pub(crate) async fn agents(
        &self,
        revision: Option<&str>,
        change: impl FnOnce(&mut Agents) -> Result<(), acp_agents::NotSaved>,
    ) -> Result<(String, Agents), acp_agents::NotSaved> {
        let _guard = self.lock.lock().await;
        acp_agents::write(&self.config_dir, revision, change)
    }
}

pub(crate) enum NotWritten {
    /// The atomic write would leave the file the owner keeps elsewhere untouched.
    Linked,
    Changed,
    Failed(std::io::Error),
}

/// Writes `persona-mcp.json` over the text `before` it was read as; the caller holds the lock.
pub(crate) fn write_servers(
    config_dir: &Path,
    before: Option<&str>,
    after: &str,
) -> Result<(), NotWritten> {
    let file = config_dir.join(crate::persona_mcp::FILE);
    if std::fs::symlink_metadata(&file).is_ok_and(|found| found.file_type().is_symlink()) {
        return Err(NotWritten::Linked);
    }
    match crate::private_file::replace_unchanged(&file, before.map(str::as_bytes), after.as_bytes())
    {
        Ok(true) => Ok(()),
        Ok(false) => Err(NotWritten::Changed),
        Err(error) => Err(NotWritten::Failed(error)),
    }
}
