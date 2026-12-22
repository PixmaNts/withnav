//! Backups from the owner's page: `GET`, `POST` and `DELETE` under `/api/v1/admin/backups`, all
//! Owner routes (`PUT`, the nightly ones' settings, is in [`super::settings`]). A backup is written by the same code as `assistant backup`, beside the data,
//! one at a time; no route sends an archive to the browser.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use assistant_api::admin::{AdminBackup, AdminBackups};
use axum::Json;
use axum::extract::State;
use axum::extract::rejection::PathRejection;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};

use super::{HostState, problem};
use crate::AssistantDirs;
use crate::backup::{PageBackup, PageBackupError};
use crate::vault::KeySource;

fn unavailable() -> Response {
    problem::problem(
        StatusCode::SERVICE_UNAVAILABLE,
        "backups_unavailable",
        vec![],
    )
}

fn failed(error: impl std::fmt::Display) -> Response {
    tracing::error!(%error, "a backup operation failed");
    problem::internal()
}

fn busy() -> Response {
    problem::problem(StatusCode::CONFLICT, "backup_running", vec![])
}

/// The command restoring `directory`, quoted for a shell.
fn restore_command(directory: &Path) -> String {
    let quoted = directory.to_string_lossy().replace('\'', r"'\''");
    format!("assistant --home NOUVEAU_DOSSIER restore '{quoted}'")
}

fn wire(backup: PageBackup) -> AdminBackup {
    AdminBackup {
        restore_command: restore_command(&backup.directory),
        name: backup.name,
        automatic: backup.automatic,
        created_at: backup.created_at,
        size_bytes: backup.size_bytes,
        complete: backup.complete,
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
fn refused(error: PageBackupError) -> Response {
    match error {
        PageBackupError::Space { .. } => problem::problem(
            StatusCode::INSUFFICIENT_STORAGE,
            "insufficient_space",
            vec![],
        ),
        PageBackupError::Location(_) => {
            tracing::warn!(%error, "the backup folder is not used");
            problem::problem(StatusCode::CONFLICT, "backup_location", vec![])
        }
        error => failed(error),
    }
}

/// Runs `work` off the runtime with the home's directories.
async fn blocking<T: Send + 'static>(
    dirs: Arc<AssistantDirs>,
    work: impl FnOnce(&AssistantDirs) -> T + Send + 'static,
) -> Result<T, tokio::task::JoinError> {
    tokio::task::spawn_blocking(move || work(&dirs)).await
}

/// `GET /api/v1/admin/backups`: the page's backups, newest first.
pub(super) async fn list(State(state): State<HostState>) -> Response {
    let Some(dirs) = state.dirs.clone() else {
        return unavailable();
    };
    let automatic = state.automatic_backups();
    let listed = blocking(dirs, move |dirs| {
        let backups = crate::backup::list_page_backups(dirs)?;
        let source = crate::vault::status(&dirs.config_dir)
            .ok()
            .and_then(|status| status.key_source);
        let (vault_key_file, vault_key_credential) =
            vault_key(source, crate::vault::key_file_path(&dirs.config_dir));
        Ok::<_, PageBackupError>(AdminBackups {
            directory: crate::backup::page_backups_dir(dirs)
                .to_string_lossy()
                .into_owned(),
            vault_key_file,
            vault_key_credential,
            not_included: crate::backup::not_included(dirs),
            backups: backups.into_iter().map(wire).collect(),
            automatic: automatic.and_then(|automatic| {
                automatic
                    .view()
                    .inspect_err(|error| {
                        tracing::warn!(%error, "the automatic backups' settings are unreadable");
                    })
                    .ok()
            }),
        })
    })
    .await;
    match listed {
        Ok(Ok(listed)) => Json(listed).into_response(),
        Ok(Err(error)) => refused(error),
        Err(error) => failed(error),
    }
}

/// `POST /api/v1/admin/backups`: `201` with the backup written; `409 backup_running` while one
/// is written or deleted, `409 backup_location`, `507 insufficient_space`.
pub(super) async fn create(State(state): State<HostState>) -> Response {
    let Some(dirs) = state.dirs.clone() else {
        return unavailable();
    };
    let Ok(permit) = state.backups_busy.clone().try_acquire_owned() else {
        return busy();
    };
    // The permit goes with the work: a browser that leaves does not free it early.
    let written = blocking(dirs, move |dirs| {
        let written = crate::backup::create_page_backup(dirs);
        drop(permit);
        written
    })
    .await;
    match written {
        Ok(Ok(backup)) => (StatusCode::CREATED, Json(wire(backup))).into_response(),
        Ok(Err(error)) => refused(error),
        Err(error) => failed(error),
    }
}

/// `DELETE /api/v1/admin/backups/{name}`: `204`, `404` for no backup of the page by that name,
/// `409 backup_running`.
pub(super) async fn delete(
    State(state): State<HostState>,
    name: Result<axum::extract::Path<String>, PathRejection>,
) -> Response {
    let Ok(axum::extract::Path(name)) = name else {
        return problem::not_found();
    };
    let Some(dirs) = state.dirs.clone() else {
        return unavailable();
    };
    let Ok(permit) = state.backups_busy.clone().try_acquire_owned() else {
        return busy();
    };
    let deleted = blocking(dirs, move |dirs| {
        let deleted = crate::backup::delete_page_backup(dirs, &name);
        drop(permit);
        deleted
    })
    .await;
    match deleted {
        Ok(Ok(true)) => StatusCode::NO_CONTENT.into_response(),
        Ok(Ok(false)) => problem::not_found(),
        Ok(Err(error)) => refused(error),
        Err(error) => failed(error),
    }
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
