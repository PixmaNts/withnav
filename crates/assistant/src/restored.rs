//! The mark `restore` leaves in a home, and what the first `serve` does with it before it starts
//! anything (docs/adr/0040-automatic-backups.md): the source home may have gone on after the
//! backup, so nothing it may have done is done a second time.
//!
//! The mark is a file of the data directory holding the restore's id, the backup's date and how far
//! its engine database had been used. It is written before any restored file and removed once
//! everything is settled, so a start cut off at any point is taken up again by the next one. An
//! older release does not read it: a home it served first is in use, and is left alone. No backup
//! copies the mark, and none is restored from one.

use assistant_core::time::instant;
use std::path::Path;

use anyhow::{Context, bail};
use assistant_engine::{Engine, RestoreSettled, RestoredHome};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::AssistantDirs;
use crate::personas::Roster;

pub(crate) const MARK_FILE: &str = "restored.mark";

/// The mark in a backup, as a manifest names it: another home's, never restored.
pub(crate) const MARK_IN_BACKUP: &str = "data/restored.mark";

#[derive(Serialize, Deserialize)]
struct Mark {
    id: String,
    /// The backup's `created_at`.
    backup_created_at: String,
    /// [`assistant_engine::restored_position`] of the backup's engine database.
    position: String,
}

/// Marks the home whose data directory is `data_dir` as restored just now from `backup_dir`, made
/// at `created_at`.
pub(crate) fn mark(data_dir: &Path, backup_dir: &Path, created_at: &str) -> anyhow::Result<()> {
    OffsetDateTime::parse(created_at, &Rfc3339)
        .with_context(|| format!("the backup's date {created_at:?} is not a date"))?;
    let mark = Mark {
        id: ulid::Ulid::generate().to_string(),
        backup_created_at: created_at.to_owned(),
        position: assistant_engine::restored_position(&backup_dir.join("data/engine.db"))
            .context("read the backup's engine database")?,
    };
    crate::dirs::create_private(data_dir)?;
    crate::private_file::write_private(&data_dir.join(MARK_FILE), &serde_json::to_vec(&mark)?)
        .map_err(anyhow::Error::msg)
}

/// Whether the home was restored and its first start has not settled it yet.
pub fn unsettled(dirs: &AssistantDirs) -> bool {
    dirs.data_dir.join(MARK_FILE).exists()
}

/// Settles a home restored and not used since; nothing without the mark. An error leaves the
/// mark, and the host must not start: its workers would do again what the backup held.
pub async fn settle(dirs: &AssistantDirs, engine: &Engine) -> anyhow::Result<()> {
    let path = dirs.data_dir.join(MARK_FILE);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error).with_context(|| advice(&path)),
    };
    sign_browsers_out(&dirs.browser_db())?;
    settle_marked(dirs, engine, &path, &bytes)
        .await
        .with_context(|| advice(&path))
}

fn advice(path: &Path) -> String {
    format!(
        "this home was restored from a backup and its first start could not be settled, so \
         nothing was started; fix the cause and start again. The mark {} asks for it: removing it \
         starts the host without settling, the browsers of the backup would then stay signed in, \
         and its unfinished runs would continue and may repeat a call the original home already made",
        path.display()
    )
}

/// Removes every browser session and pending link of a restored home: the backup still holds those
/// of the browsers disconnected since it was made. The rest of that database, the password account
/// included, is kept. `restore` does it at its end, and the first start again while the mark is
/// there: a restore killed in between leaves the database as it was copied.
pub(crate) fn sign_browsers_out(browser_db: &Path) -> anyhow::Result<()> {
    if !browser_db.is_file() {
        return Ok(());
    }
    crate::pairing::PairingStore::open(browser_db)
        .and_then(|mut store| store.clear())
        .map(|_| ())
        .map_err(|error| {
            anyhow::anyhow!(
                "the browsers of the backup could not be signed out, so this restored home is not \
                 served: {}: {error:#}. Fix the cause and start again; if the file is damaged, \
                 remove it first and sign in again with a link: it holds the browsers, the links and \
                 the password account",
                browser_db.display()
            )
        })
}

async fn settle_marked(
    dirs: &AssistantDirs,
    engine: &Engine,
    path: &Path,
    bytes: &[u8],
) -> anyhow::Result<()> {
    let mark: Mark = serde_json::from_slice(bytes).context("the mark is unreadable")?;
    let backup_at = OffsetDateTime::parse(&mark.backup_created_at, &Rfc3339)
        .context("the mark's date is unreadable")?;
    let roster = Roster::load(&dirs.personas_dir)?;
    let automatic = roster
        .personas()
        .filter(|persona| roster.definition(*persona).is_some_and(|d| d.auto_tasks))
        .map(|persona| persona.id().to_owned())
        .collect();
    let home = RestoredHome {
        id: mark.id,
        backup_ms: instant::to_ms(backup_at).context("the backup's date is out of range")?,
        position: mark.position,
    };
    let at = |ms: i64| instant::from_ms(ms).context("the engine's clock is out of range");
    match engine.settle_restored(home, automatic).await? {
        RestoreSettled::ClockBehind { now_ms } => bail!(
            "the machine's clock says {}, but the backup was made at {}: set the clock, then \
             start again",
            at(now_ms)?.format(&Rfc3339)?,
            mark.backup_created_at
        ),
        RestoreSettled::InUse => {
            tracing::warn!("the restored home was already in use: nothing is stopped");
            eprintln!("restored home: already in use, nothing was stopped; see the incident");
        }
        settled @ (RestoreSettled::Stopped(_) | RestoreSettled::Already) => {
            // After the commit, which alone tells that the home was not in use; a start cut off
            // in between comes back here, the mark being still there.
            let now = at(engine.current_time_ms())?;
            crate::extensions::keep_messages_from_telegram(dirs)
                .context("the messages that waited in the extensions cannot be held")?;
            if let Err(error) = crate::telegram::skip_replayed(dirs, now, engine.owner_zone().1) {
                // The channel refuses a state it cannot read or write, so it replays nothing.
                tracing::warn!(%error, "the Telegram channel's state is left as restored");
            }
            if let RestoreSettled::Stopped(stopped) = settled {
                eprintln!(
                    "restored home: stopped {stopped} unfinished runs, nothing is sent again; see the incident"
                );
            }
        }
    }
    std::fs::remove_file(path).context("the mark cannot be removed")?;
    std::fs::File::open(&dirs.data_dir)?.sync_all()?;
    Ok(())
}
