//! Forward-only schema upgrades. An interrupted upgrade requires manual recovery.

use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, TransactionBehavior};

#[derive(Debug, thiserror::Error)]
pub(crate) enum MigrationError {
    #[error("database version {found} is newer than supported version {supported}")]
    Newer { found: i64, supported: i64 },
    #[error("invalid migration registry: {0}")]
    Registry(&'static str),
    #[error(
        "migration recovery required; inspect {marker}, database version and backup: if the upgrade did not commit, move the backup aside and remove the marker before retrying; if committed, remove the marker"
    )]
    Recovery { marker: PathBuf },
    #[error("migration file operation failed for {path}: {source}")]
    File {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("migration backup path is not valid UTF-8: {0}")]
    InvalidBackupPath(PathBuf),
    #[error("migration database operation failed: {0}")]
    Database(#[from] rusqlite::Error),
}

struct Migration {
    version: i64,
    sql: &'static str,
}

// A registered migration is never edited or renumbered: a database that already ran it would
// keep the old schema under the same version. A schema change is a new, higher entry.
// The order follows the foreign keys: definitions, then events and runs, tasks, effects, cards.
const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        sql: include_str!("definition_grant_settings.sql"),
    },
    Migration {
        version: 2,
        sql: include_str!("event_workflow_run.sql"),
    },
    Migration {
        version: 3,
        sql: include_str!("task.sql"),
    },
    Migration {
        version: 4,
        sql: include_str!("node_effect_output.sql"),
    },
    Migration {
        version: 5,
        sql: include_str!("effect_checkpoint.sql"),
    },
    Migration {
        version: 6,
        sql: include_str!("card.sql"),
    },
    Migration {
        version: 7,
        sql: include_str!("dispatcher.sql"),
    },
    Migration {
        version: 8,
        sql: include_str!("waiting_task.sql"),
    },
    // The change log's final shape is settled with the web stream
    // (docs/architecture/assistant-tech/07-inputs-and-apis.md, section 5); this is the shape the
    // settings writer uses today.
    Migration {
        version: 9,
        sql: include_str!("settings_change_log.sql"),
    },
    Migration {
        version: 10,
        sql: include_str!("output_per_run.sql"),
    },
    Migration {
        version: 11,
        sql: include_str!("definition_change_version.sql"),
    },
    Migration {
        version: 12,
        sql: include_str!("card_withdrawal.sql"),
    },
    Migration {
        version: 13,
        sql: include_str!("task_external_text.sql"),
    },
    Migration {
        version: 14,
        sql: include_str!("timer.sql"),
    },
    Migration {
        version: 15,
        sql: include_str!("mission.sql"),
    },
    Migration {
        version: 16,
        sql: include_str!("mail_intake.sql"),
    },
    Migration {
        version: 17,
        sql: include_str!("mail_screening.sql"),
    },
    Migration {
        version: 18,
        sql: include_str!("mail_extraction.sql"),
    },
    Migration {
        version: 19,
        sql: include_str!("workflow_pause_control.sql"),
    },
    Migration {
        version: 20,
        sql: include_str!("task_auto_start.sql"),
    },
    Migration {
        version: 21,
        sql: include_str!("seen_key.sql"),
    },
    Migration {
        version: 22,
        sql: include_str!("run_finished_sequence.sql"),
    },
    Migration {
        version: 23,
        sql: include_str!("task_result_request.sql"),
    },
    Migration {
        version: 24,
        sql: include_str!("task_dependency.sql"),
    },
    Migration {
        version: 25,
        sql: include_str!("workflow_call.sql"),
    },
    Migration {
        version: 26,
        sql: include_str!("nested_workflow_call.sql"),
    },
    Migration {
        version: 27,
        sql: include_str!("workflow_call_output_contract.sql"),
    },
    Migration {
        version: 28,
        sql: include_str!("delegation_attempt.sql"),
    },
    Migration {
        version: 29,
        sql: include_str!("agent_call.sql"),
    },
    Migration {
        version: 30,
        sql: include_str!("admin_discovery.sql"),
    },
    Migration {
        version: 31,
        sql: include_str!("run_schedule.sql"),
    },
    Migration {
        version: 32,
        sql: include_str!("run_retention.sql"),
    },
    Migration {
        version: 33,
        sql: include_str!("kept_display.sql"),
    },
    Migration {
        version: 34,
        sql: include_str!("extension.sql"),
    },
    Migration {
        version: 35,
        sql: include_str!("extension_meeting.sql"),
    },
    Migration {
        version: 36,
        sql: include_str!("extension_action.sql"),
    },
    Migration {
        version: 37,
        sql: include_str!("extension_message.sql"),
    },
    Migration {
        version: 38,
        sql: include_str!("extension_answer.sql"),
    },
    Migration {
        version: 39,
        sql: include_str!("agent_call_unknown.sql"),
    },
    Migration {
        version: 40,
        sql: include_str!("task_agent.sql"),
    },
];

/// The migrations that rebuild a table others refer to. SQLite would refuse to drop it, or drop
/// what refers to it: the foreign keys are off while they run, and every one is checked before
/// the commit.
const REBUILDS: &[i64] = &[34];

/// The highest schema version this build's migrations define.
pub(super) fn latest_version() -> i64 {
    MIGRATIONS.last().map_or(0, |migration| migration.version)
}

pub(super) fn migrate(connection: &mut Connection, path: &Path) -> Result<(), MigrationError> {
    apply(connection, path, MIGRATIONS)
}

/// Apply the registered schema to a private in-memory connection without a path, backup, marker
/// or filesystem sync: the schema is the same MIGRATIONS list, in one transaction.
pub(super) fn migrate_memory(connection: &mut Connection) -> Result<(), MigrationError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for migration in MIGRATIONS {
        transaction.execute_batch(migration.sql)?;
        transaction.pragma_update(None, "user_version", migration.version)?;
    }
    transaction.commit()?;
    Ok(())
}

/// Bring an empty database to schema `version`, as a release of that time left it.
#[cfg(test)]
pub(super) fn migrate_to_for_test(connection: &mut Connection, path: &Path, version: usize) {
    apply(connection, path, &MIGRATIONS[..version]).unwrap();
}

/// The file that stays beside the database at `path` while a migration runs, and after it failed.
pub fn migration_marker(path: &Path) -> PathBuf {
    sidecar(path, ".migration-in-progress")
}

/// The names of the copies taken beside the database at `path` before a migration.
pub fn pre_migration_copies(path: &Path) -> BTreeSet<OsString> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return BTreeSet::new();
    };
    let mut prefix = name.to_owned();
    prefix.push(".pre-migration-");
    let prefix = prefix.to_string_lossy().into_owned();
    std::fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|file| {
            let file = file.to_string_lossy();
            file.starts_with(&prefix) && file.ends_with(".db")
        })
        .collect()
}

pub(super) fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn file_error(path: &Path, source: std::io::Error) -> MigrationError {
    MigrationError::File {
        path: path.to_owned(),
        source,
    }
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> Result<(), MigrationError> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::File::open(parent)
        .and_then(|file| file.sync_all())
        .map_err(|e| file_error(parent, e))
}

#[cfg(not(unix))]
fn sync_parent(_path: &Path) -> Result<(), MigrationError> {
    Ok(())
}

fn apply(
    connection: &mut Connection,
    path: &Path,
    migrations: &[Migration],
) -> Result<(), MigrationError> {
    apply_with_before_commit(connection, path, migrations, || {})
}

fn apply_with_before_commit(
    connection: &mut Connection,
    path: &Path,
    migrations: &[Migration],
    before_commit: impl FnOnce(),
) -> Result<(), MigrationError> {
    let mut last = 0;
    for migration in migrations {
        if migration.version <= last || migration.version > i32::MAX.into() {
            return Err(MigrationError::Registry(
                "versions must be positive, strictly increasing SQLite user_version values",
            ));
        }
        last = migration.version;
    }
    let marker = migration_marker(path);
    // A marker is deliberately retained after an error or process death.
    if marker.try_exists().map_err(|e| file_error(&marker, e))? {
        return Err(MigrationError::Recovery { marker });
    }
    let current: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if current > last {
        return Err(MigrationError::Newer {
            found: current,
            supported: last,
        });
    }
    if current != 0 && !migrations.iter().any(|m| m.version == current) {
        return Err(MigrationError::Registry(
            "database version is absent from the migration registry",
        ));
    }
    if current == last {
        return Ok(());
    }

    let backup = sidecar(path, &format!(".pre-migration-{current}-to-{last}.db"));
    let backup_name = backup
        .to_str()
        .ok_or_else(|| MigrationError::InvalidBackupPath(backup.clone()))?;
    if backup.try_exists().map_err(|e| file_error(&backup, e))? {
        return Err(MigrationError::File {
            path: backup,
            source: std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "pre-migration backup exists; inspect and move it aside before retrying",
            ),
        });
    }
    let mut guard = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&marker)
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(MigrationError::Recovery { marker });
        }
        Err(error) => return Err(file_error(&marker, error)),
    };
    writeln!(
        guard,
        "from={current}\nto={last}\nbackup={}",
        backup.display()
    )
    .map_err(|e| file_error(&marker, e))?;
    guard.sync_all().map_err(|e| file_error(&marker, e))?;
    drop(guard);
    sync_parent(&marker)?;

    // VACUUM INTO refuses an existing nonempty destination; never replace a backup.
    connection.execute("VACUUM main INTO ?1", [backup_name])?;
    fs::File::open(&backup)
        .and_then(|file| file.sync_all())
        .map_err(|e| file_error(&backup, e))?;
    sync_parent(&backup)?;

    let inside_sql = Arc::new(AtomicBool::new(false));
    let guard_sql = Arc::clone(&inside_sql);
    connection.authorizer(Some(move |ctx: AuthContext<'_>| {
        if guard_sql.load(Ordering::Relaxed)
            && matches!(
                ctx.action,
                AuthAction::Transaction { .. }
                    | AuthAction::Savepoint { .. }
                    | AuthAction::Attach { .. }
                    | AuthAction::Detach { .. }
                    | AuthAction::Pragma { .. }
                    | AuthAction::Unknown { .. }
            )
        {
            Authorization::Deny
        } else {
            Authorization::Allow
        }
    }))?;
    let rebuilds = migrations
        .iter()
        .any(|m| m.version > current && REBUILDS.contains(&m.version));
    let enforced: bool = connection.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
    if rebuilds {
        connection.pragma_update(None, "foreign_keys", false)?;
    }
    let result = (|| {
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let locked_version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if locked_version != current {
            return Err(MigrationError::Registry(
                "database version changed during backup",
            ));
        }
        for migration in migrations.iter().filter(|m| m.version > current) {
            inside_sql.store(true, Ordering::Relaxed);
            let result = tx.execute_batch(migration.sql);
            inside_sql.store(false, Ordering::Relaxed);
            result?;
            tx.pragma_update(None, "user_version", migration.version)?;
        }
        if rebuilds
            && tx
                .prepare("SELECT 1 FROM pragma_foreign_key_check")?
                .exists([])?
        {
            return Err(MigrationError::Registry(
                "a rebuilt table left a reference without its row",
            ));
        }
        before_commit();
        tx.commit()?;
        Ok(())
    })();
    if rebuilds {
        connection.pragma_update(None, "foreign_keys", enforced)?;
    }
    connection.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    result?;
    fs::remove_file(&marker).map_err(|e| file_error(&marker, e))?;
    sync_parent(&marker)?;
    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod event_schema_tests;

#[cfg(test)]
mod effect_schema_tests;

#[cfg(test)]
mod definition_schema_tests;

#[cfg(test)]
mod assembly_tests;
