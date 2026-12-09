//! Forward-only schema upgrades. An interrupted upgrade requires manual recovery.

use std::{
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

// Numbers are assigned only when the corresponding schema is integrated.
const MIGRATIONS: &[Migration] = &[];

pub(super) fn migrate(connection: &mut Connection, path: &Path) -> Result<(), MigrationError> {
    apply(connection, path, MIGRATIONS)
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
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
    let marker = sidecar(path, ".migration-in-progress");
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
        before_commit();
        tx.commit()?;
        Ok(())
    })();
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
