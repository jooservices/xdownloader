//! Checked database opening, verified backups, and product version upgrades.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OpenFlags, params};

use crate::{Migration, Pool, StoreError, migrate, open};

/// Result of opening a database after checking its product version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// The database already matches the supported product version.
    Ready,
    /// The database was upgraded; `backup` is the verified pre-upgrade copy.
    Upgraded { backup: PathBuf },
}

const BACKUP_PREFIX: &str = "engine-";
const BACKUP_LIMIT: usize = 3;

fn database_version(path: &Path) -> Result<u32, StoreError> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    Ok(connection.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

fn backup_path(path: &Path, version: u32) -> Result<PathBuf, StoreError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let directory = parent.join("backups");
    std::fs::create_dir_all(&directory).map_err(sql_error)?;
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(sql_error)?
        .as_nanos();
    Ok(unique_backup_path(&directory, version, time))
}

fn unique_backup_path(directory: &Path, version: u32, mut timestamp: u128) -> PathBuf {
    loop {
        let candidate = directory.join(format!("engine-{version}-{timestamp}.db"));
        if !candidate.exists() {
            return candidate;
        }
        timestamp += 1;
    }
}

pub(crate) fn validate_integrity(integrity: String) -> Result<(), StoreError> {
    if integrity == "ok" {
        Ok(())
    } else {
        Err(StoreError::Damaged(integrity))
    }
}

fn create_backup(path: &Path, version: u32) -> Result<PathBuf, StoreError> {
    let backup = backup_path(path, version)?;
    let connection = Connection::open(path)?;
    let backup_name = backup
        .to_str()
        .ok_or_else(|| StoreError::Sql("backup path is not valid UTF-8".into()))?;
    connection.execute("VACUUM INTO ?1", params![backup_name])?;
    let copied = Connection::open_with_flags(&backup, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let integrity: String = copied.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    validate_integrity(integrity)?;
    drop(copied);
    drop(connection);
    trim_backups(backup.parent().unwrap_or_else(|| Path::new(".")))?;
    Ok(backup)
}

fn trim_backups(directory: &Path) -> Result<(), StoreError> {
    let mut backups = std::fs::read_dir(directory)
        .map_err(sql_error)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(sql_error)?
        .into_iter()
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(BACKUP_PREFIX) && name.ends_with(".db"))
        })
        .collect::<Vec<_>>();
    backups.sort();
    let remove_count = backups.len().saturating_sub(BACKUP_LIMIT);
    for path in backups.into_iter().take(remove_count) {
        std::fs::remove_file(path).map_err(sql_error)?;
    }
    Ok(())
}

pub(crate) fn sql_error(error: impl std::fmt::Display) -> StoreError {
    StoreError::Sql(error.to_string())
}

fn remove_sidecar(path: &Path, suffix: &str) -> Result<(), StoreError> {
    let mut sidecar = path.as_os_str().to_owned();
    sidecar.push(suffix);
    let sidecar = PathBuf::from(sidecar);
    match std::fs::remove_file(sidecar) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(sql_error(error)),
    }
}

pub(crate) fn restore(path: &Path, backup: &Path) -> Result<(), StoreError> {
    remove_sidecar(path, "-wal")?;
    remove_sidecar(path, "-shm")?;
    std::fs::copy(backup, path).map_err(sql_error)?;
    Ok(())
}

async fn apply_modules(pool: &Pool, modules: &[&[Migration]]) -> Result<(), StoreError> {
    for migrations in modules {
        let module = migrations
            .first()
            .map_or("kit", |migration| migration.module);
        migrate(pool, module, migrations).await?;
    }
    Ok(())
}

async fn set_database_version(pool: &Pool, version: u32) -> Result<(), StoreError> {
    pool.write(move |transaction| {
        transaction.pragma_update(None, "user_version", version)?;
        Ok(())
    })
    .await
}

async fn restore_after_failure(
    pool: Pool,
    path: &Path,
    backup: &Path,
    error: StoreError,
) -> StoreError {
    drop(pool);
    match restore(path, backup) {
        Ok(()) => StoreError::UpgradeFailed(error.to_string()),
        Err(restore_error) => StoreError::UpgradeFailed(format!(
            "{}; backup restoration failed: {}",
            error, restore_error
        )),
    }
}

async fn keep_or_restore(
    pool: Pool,
    path: &Path,
    backup: &Path,
    result: Result<(), StoreError>,
) -> Result<Pool, StoreError> {
    match result {
        Ok(()) => Ok(pool),
        Err(error) => Err(restore_after_failure(pool, path, backup, error).await),
    }
}

/// Open a database, refusing newer versions and backing up before applying older migrations.
///
/// # Errors
/// Returns [`StoreError::Newer`] without modifying a newer database. Returns
/// [`StoreError::UpgradeFailed`] after restoring the verified backup if a migration fails.
pub async fn open_checked(
    path: &Path,
    supported: u32,
    modules: &[&[Migration]],
) -> Result<(Pool, Opened), StoreError> {
    let found = if path.exists() {
        database_version(path)?
    } else {
        0
    };
    if found > supported {
        return Err(StoreError::Newer { found, supported });
    }
    if found == supported {
        return Ok((open(path).await?, Opened::Ready));
    }

    let backup = create_backup(path, found)?;
    let pool = open(path).await?;
    let result = apply_modules(&pool, modules).await;
    let pool = keep_or_restore(pool, path, &backup, result).await?;
    let result = set_database_version(&pool, supported).await;
    let pool = keep_or_restore(pool, path, &backup, result).await?;
    Ok((pool, Opened::Upgraded { backup }))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_backup_name_moves_past_an_existing_timestamp() {
        let directory = TempDir::new().expect("temp dir");
        let existing = directory.path().join("engine-1-7.db");
        fs::write(&existing, "backup").expect("existing backup");
        assert_eq!(
            unique_backup_path(directory.path(), 1, 7),
            directory.path().join("engine-1-8.db")
        );
    }

    #[test]
    fn backup_integrity_must_be_ok() {
        assert_eq!(validate_integrity("ok".into()), Ok(()));
        assert_eq!(
            validate_integrity("corrupt".into()),
            Err(StoreError::Damaged("corrupt".into()))
        );
    }

    #[test]
    fn sidecar_removal_accepts_missing_files_and_reports_other_errors() {
        let directory = TempDir::new().expect("temp dir");
        let database = directory.path().join("engine.db");
        assert_eq!(remove_sidecar(&database, "-wal"), Ok(()));
        fs::create_dir(database.with_file_name("engine.db-wal")).expect("sidecar directory");
        assert!(matches!(
            remove_sidecar(&database, "-wal"),
            Err(StoreError::Sql(_))
        ));
    }

    #[tokio::test]
    async fn a_restore_failure_is_reported_with_the_upgrade_code() {
        let directory = TempDir::new().expect("temp dir");
        let database = directory.path().join("engine.db");
        let pool = open(&database).await.expect("pool");
        let backup = directory.path().join("backup.db");
        fs::write(&backup, "backup").expect("backup file");
        let invalid_target = directory.path().join("target");
        fs::create_dir(&invalid_target).expect("target directory");
        let error = restore_after_failure(pool, &invalid_target, &backup, StoreError::Busy).await;
        assert_eq!(error.code(), "store.upgrade_failed");
        assert!(error.to_string().contains("backup restoration failed"));
    }

    #[tokio::test]
    async fn a_version_write_failure_restores_the_backup() {
        let directory = TempDir::new().expect("temp dir");
        let database = directory.path().join("engine.db");
        let pool = open(&database).await.expect("pool");
        let backup = directory.path().join("backup.db");
        fs::write(&backup, "backup").expect("backup file");
        let error = keep_or_restore(pool, &database, &backup, Err(StoreError::Busy))
            .await
            .err()
            .expect("restore error");
        assert_eq!(error.code(), "store.upgrade_failed");
        assert_eq!(fs::read(database).expect("restored database"), b"backup");
    }

    #[test]
    fn sqlite_io_errors_map_to_store_errors() {
        assert_eq!(
            sql_error("disk issue"),
            StoreError::Sql("disk issue".into())
        );
    }
}
