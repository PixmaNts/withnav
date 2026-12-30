//! Backups from the owner's page: `GET`, `POST` and `DELETE` under `/api/v1/admin/backups`, all
//! Owner routes (`PUT`, the nightly ones' settings, is in [`super::settings`]). A backup is written by the same code as `bosco backup`, beside the data,
//! one at a time; no route sends an archive to the browser.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use bosco_core::api::admin::{AdminBackup, AdminBackups};

use super::HostState;
use super::problem::{self, Refusal};
use super::request::{PathOf, off_runtime};
use crate::BoscoDirs;
use crate::auto_backup::AutoBackups;
use crate::backup::{PageBackup, PageBackupError};
use crate::vault::KeySource;

/// The command restoring `directory`, quoted for a shell.
fn restore_command(directory: &Path) -> String {
    let quoted = directory.to_string_lossy().replace('\'', r"'\''");
    format!("bosco --home NOUVEAU_DOSSIER restore '{quoted}'")
}

fn wire(backup: PageBackup) -> AdminBackup {
    AdminBackup {
        restore_command: restore_command(&backup.directory),
        name: backup.name,
        automatic: backup.automatic,
        created_at: backup.created_at,
        size_bytes: backup.size_bytes,
        complete: backup.complete,
        other_version: backup.other_version,
        not_included: backup.not_included,
    }
}

/// Where the owner finds the vault key to keep: the systemd credential by its name, since its
/// runtime path is gone once the service stops, else the file.
fn vault_key(source: Option<KeySource>, path: Option<PathBuf>) -> (Option<String>, Option<String>) {
    match source {
        Some(KeySource::Credential) => (None, Some(crate::vault::CREDENTIAL_NAME.to_owned())),
        _ => (path.map(|path| path.to_string_lossy().into_owned()), None),
    }
}

/// `409 backup_location` for a backup folder that may not be used, else `500`.
fn refused(error: PageBackupError) -> Refusal {
    match error {
        PageBackupError::Location(_) => {
            tracing::warn!(%error, "the backup folder is not used");
            problem::conflict("backup_location").into()
        }
        error => problem::failed("a backup operation failed")(error),
    }
}

/// The home's directories.
fn home(state: &HostState) -> Result<Arc<BoscoDirs>, Refusal> {
    let status = StatusCode::SERVICE_UNAVAILABLE;
    let unavailable = || problem::problem(status, "backups_unavailable", vec![]);
    state.dirs.clone().ok_or_else(|| unavailable().into())
}

/// Runs `work` off the runtime, alone among the writes and deletions of backups. The permit goes
/// with the work: a browser that leaves does not free it early.
async fn one_at_a_time<T: Send + 'static>(
    state: &HostState,
    work: impl FnOnce(&BoscoDirs) -> Result<T, PageBackupError> + Send + 'static,
) -> Result<T, Refusal> {
    let dirs = home(state)?;
    let Ok(permit) = state.backups_busy.clone().try_acquire_owned() else {
        return Err(problem::conflict("backup_running").into());
    };
    let done = off_runtime(move || {
        let done = work(&dirs);
        drop(permit);
        done
    });
    done.await?.map_err(refused)
}

/// The page's backups, newest first.
pub(super) async fn list(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let dirs = home(&state)?;
    let automatic = state.automatic_backups();
    let listed = off_runtime(move || listing(&dirs, automatic.as_deref())).await?;
    Ok(Json(listed.map_err(refused)?))
}

fn listing(
    dirs: &BoscoDirs,
    automatic: Option<&AutoBackups>,
) -> Result<AdminBackups, PageBackupError> {
    let backups = crate::backup::list_page_backups(dirs)?;
    let source = crate::vault::status(&dirs.config_dir)
        .ok()
        .and_then(|status| status.key_source);
    let (vault_key_file, vault_key_credential) =
        vault_key(source, crate::vault::key_file_path(&dirs.config_dir));
    let automatic = automatic.and_then(|automatic| {
        automatic
            .view()
            .inspect_err(|error| {
                tracing::warn!(%error, "the automatic backups' settings are unreadable");
            })
            .ok()
    });
    Ok(AdminBackups {
        directory: crate::backup::page_backups_dir(dirs)
            .to_string_lossy()
            .into_owned(),
        vault_key_file,
        vault_key_credential,
        not_included: crate::backup::not_included(dirs),
        backups: backups.into_iter().map(wire).collect(),
        automatic,
    })
}

/// `201` with the backup written; `409 backup_running` while one is written or deleted.
pub(super) async fn create(State(state): State<HostState>) -> Result<impl IntoResponse, Refusal> {
    let written = one_at_a_time(&state, crate::backup::create_page_backup).await?;
    Ok((StatusCode::CREATED, Json(wire(written))))
}

/// `204`, `404` for no backup of the page by that name, `409 backup_running`.
pub(super) async fn delete(
    State(state): State<HostState>,
    PathOf(name): PathOf,
) -> Result<StatusCode, Refusal> {
    let deleted = one_at_a_time(&state, move |dirs| {
        crate::backup::delete_page_backup(dirs, &name)
    });
    if !deleted.await? {
        return Err(problem::not_found().into());
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Given a vault key given by a systemd credential, then one read from a file
    // When the page says where the key is
    // Then the credential is named, never its runtime path, and the file by its path
    #[test]
    fn a_credential_key_is_named_and_a_file_key_shown_by_its_path() {
        let path = Some(PathBuf::from("/run/credentials/x.service/vault-key"));
        assert_eq!(
            vault_key(Some(KeySource::Credential), path),
            (None, Some("vault-key".to_owned()))
        );
        assert_eq!(
            vault_key(Some(KeySource::Default), Some(PathBuf::from("/k"))),
            (Some("/k".to_owned()), None)
        );
    }
}
