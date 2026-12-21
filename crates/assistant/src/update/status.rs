//! The progress of one update, as the detached helper writes it and the host serves it at
//! `GET /api/v1/admin/update/status`.
//!
//! The file lives in the home's data folder, not in either process's memory: the host that
//! started the update is stopped halfway through it, and the one serving the page afterwards is a
//! new process (the new release, or the old one again after a rollback).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where an update stands. `download` to `health` are in progress; `done` and `failed` end it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// No update was ever started on this home.
    Idle,
    Download,
    Signature,
    Install,
    Restart,
    Health,
    Done,
    Failed,
}

impl Step {
    /// Whether the update is still running.
    pub fn in_progress(self) -> bool {
        matches!(
            self,
            Self::Download | Self::Signature | Self::Install | Self::Restart | Self::Health
        )
    }
}

/// What a failed update put back, so the owner reads what state the home is in.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Restored {
    /// `bin/current` points at the previous release again.
    pub pointer: bool,
    /// engine.db was put back from the copy taken before the new release migrated it.
    pub database: bool,
    /// The previous release answered its health check after the rollback.
    pub previous_running: bool,
}

/// One update's progress.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UpdateStatus {
    pub step: Step,
    /// The release being installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The release that was running when the update started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// For `failed`: the step that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_step: Option<Step>,
    /// For `failed`: why, in one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// For `failed`: what was put back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restored: Option<Restored>,
    /// For `failed`: where `bin/current` points once the helper stopped, read from the disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pointer: Option<String>,
    /// An in-progress step whose helper no longer runs: it died without writing an end, so the
    /// step will never move and another install may start. Computed when read, never stored.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stale: bool,
    /// When this step was written (RFC 3339).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
}

impl UpdateStatus {
    /// No update recorded.
    pub fn idle() -> Self {
        Self {
            step: Step::Idle,
            version: None,
            from: None,
            failed_step: None,
            reason: None,
            restored: None,
            pointer: None,
            stale: false,
            updated_at: None,
        }
    }

    /// An update of `from` to `version`, at `step`.
    pub fn at(step: Step, version: &str, from: &str) -> Self {
        Self {
            step,
            version: Some(version.to_owned()),
            from: Some(from.to_owned()),
            ..Self::idle()
        }
    }
}

/// The status file of the home whose data folder is `data_dir`.
pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join("update").join("status.json")
}

/// The recorded status, or `None` when no update ever started.
///
/// # Errors
/// An unreadable or malformed file.
pub fn read(path: &Path) -> io::Result<Option<UpdateStatus>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Replaces the status file with `status`, stamped now: written beside it and renamed, so the
/// host never serves half a file.
///
/// # Errors
/// The folder or the file could not be written.
pub fn write(path: &Path, status: &UpdateStatus) -> io::Result<()> {
    let mut status = status.clone();
    status.stale = false;
    status.updated_at = time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .ok();
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "status path has no folder"))?;
    // The status names the home's paths and releases: private to the owner like the data folder.
    crate::dirs::create_private(parent).map_err(io::Error::other)?;
    let bytes = serde_json::to_vec_pretty(&status).map_err(io::Error::other)?;
    let next = parent.join(".status.json.next");
    fs::write(&next, bytes)?;
    fs::rename(&next, path)
}
