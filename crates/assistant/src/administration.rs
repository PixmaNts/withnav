//! What the owner changes of Bosco, saved in one place: by Administration's routes and by his
//! acceptance of a proposal, with what takes each change into effect.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use assistant_api::admin::{
    AdminAutomaticBackupsWrite, AdminConversationWrite, AdminSettingsWrite, AdminTimeZoneWrite,
};
use assistant_engine::Engine;

use crate::acp_agents::{self, Agents, NotSaved, Tries};
use crate::persona_host::HostCore;
use crate::settings::{
    self, BackupsWriteOutcome, ConversationWriteOutcome, SettingsWriteOutcome, TimeZoneWriteOutcome,
};
use crate::telegram::TelegramRuntime;

#[derive(Clone)]
pub(crate) struct Administration {
    pub(crate) engine: Engine,
    pub(crate) config_dir: PathBuf,
    /// Serialises writes so two saves cannot both read one revision.
    pub(crate) lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) telegram: Option<Arc<TelegramRuntime>>,
    /// The personas served, when the host has conversations.
    pub(crate) personas: Option<Arc<HostCore>>,
    /// The tries of outside agents.
    pub(crate) tries: Arc<Tries>,
}

impl Administration {
    pub(crate) async fn settings(
        &self,
        request: &AdminSettingsWrite,
    ) -> Result<SettingsWriteOutcome, String> {
        let _guard = self.lock.lock().await;
        let outcome = settings::write(&self.config_dir, request)?;
        if matches!(outcome, SettingsWriteOutcome::Applied(_)) {
            // In effect at once: the channel is replaced.
            if let Some(runtime) = &self.telegram {
                runtime.apply().await;
            }
            self.engine.notify_board_changed();
        }
        Ok(outcome)
    }

    pub(crate) async fn time_zone(
        &self,
        request: &AdminTimeZoneWrite,
    ) -> Result<TimeZoneWriteOutcome, String> {
        let _guard = self.lock.lock().await;
        let outcome = settings::write_time_zone(&self.config_dir, request)?;
        if let TimeZoneWriteOutcome::Applied(zone) = outcome {
            self.engine.set_owner_zone(zone).await.map_err(|error| {
                format!("applying the time zone failed; it applies at next start: {error}")
            })?;
        }
        Ok(outcome)
    }

    /// `Err` for a `config.json` that cannot be used.
    pub(crate) async fn conversations(
        &self,
        request: AdminConversationWrite,
    ) -> Result<ConversationWriteOutcome, String> {
        let config_dir = self.config_dir.clone();
        // Off the runtime: the file's lock may be held by another process.
        let outcome = tokio::task::spawn_blocking(move || {
            settings::write_conversations(&config_dir, &request).map_err(|e| e.to_string())
        })
        .await
        .map_err(|error| error.to_string())??;
        if matches!(outcome, ConversationWriteOutcome::Applied(_))
            && let Some(host) = &self.personas
        {
            // Open conversations take it up at their next message.
            let saved = host.edits.lock().await;
            host.put_all_in_service(saved).await;
        }
        Ok(outcome)
    }

    pub(crate) async fn backups(
        &self,
        request: &AdminAutomaticBackupsWrite,
    ) -> Result<BackupsWriteOutcome, String> {
        let _guard = self.lock.lock().await;
        settings::write_backups(&self.config_dir, request)
    }

    /// Saves `change` of the outside agents, see [`acp_agents::write`].
    pub(crate) async fn agents(
        &self,
        revision: Option<&str>,
        change: impl FnOnce(&mut Agents) -> Result<(), NotSaved>,
    ) -> Result<(String, Agents), NotSaved> {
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
