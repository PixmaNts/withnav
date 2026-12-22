//! The mark `restore` leaves in a home, and what the first `serve` does with it before it starts
//! anything (docs/adr/0040-automatic-backups.md): the source home may have gone on after the
//! backup, so nothing it may have done is done a second time.
//!
//! The mark is a file of the data directory holding the restore's id. It is written before any
//! restored file and removed once everything is settled, so a start cut off at any point is taken
//! up again by the next one. An older release does not read it. No backup copies it.

use std::path::Path;

use anyhow::Context;
use assistant_engine::Engine;
use time::OffsetDateTime;

use crate::AssistantDirs;
use crate::personas::Roster;

pub(crate) const MARK_FILE: &str = "restored.mark";

/// Marks the home whose data directory is `data_dir` as restored just now.
pub(crate) fn mark(data_dir: &Path) -> anyhow::Result<()> {
    crate::dirs::create_private(data_dir)?;
    let id = ulid::Ulid::generate().to_string();
    crate::settings::write_private(&data_dir.join(MARK_FILE), id.as_bytes())
        .map_err(anyhow::Error::msg)
}

/// Settles a home restored and not started since; nothing without the mark. An error leaves the
/// mark, and the host must not start: its workers would do again what the backup held.
pub async fn settle(dirs: &AssistantDirs, engine: &Engine) -> anyhow::Result<()> {
    let path = dirs.data_dir.join(MARK_FILE);
    let id = match std::fs::read_to_string(&path) {
        Ok(id) => id,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| format!("read {}", path.display())),
    };
    let roster = Roster::load(&dirs.personas_dir)?;
    let automatic = roster
        .personas()
        .filter(|persona| roster.definition(*persona).is_some_and(|d| d.auto_tasks))
        .map(|persona| persona.id().to_owned())
        .collect();
    let now = OffsetDateTime::from_unix_timestamp_nanos(
        i128::from(engine.current_time_ms()) * 1_000_000,
    )?;
    if let Err(error) = crate::telegram::skip_replayed(dirs, now, engine.owner_zone().1) {
        // The channel refuses a state it cannot read or write, so it replays nothing either.
        tracing::warn!(%error, "the Telegram channel's state is left as restored");
    }
    if let Some(stopped) = engine
        .settle_restored(id.trim(), automatic)
        .await
        .context("settling the restored home")?
    {
        eprintln!(
            "restored home: stopped {stopped} unfinished runs, nothing is sent again; see the incident"
        );
    }
    std::fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
    std::fs::File::open(&dirs.data_dir)?.sync_all()?;
    Ok(())
}
