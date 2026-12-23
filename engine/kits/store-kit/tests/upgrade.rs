use std::path::Path;

use rusqlite::Connection;
use tempfile::TempDir;
use xd_store_kit::{Migration, StoreError, open_checked};

const fn migration(module: &'static str, version: u32, sql: &'static str) -> Migration {
    Migration {
        module,
        version,
        sql,
    }
}

fn database(path: &Path, version: u32) {
    let connection = Connection::open(path).expect("database");
    connection
        .execute_batch(&format!("PRAGMA user_version = {version};"))
        .expect("user version");
}

#[tokio::test]
async fn ac1_verified_backup_precedes_module_migration() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    database(&path, 1);
    Connection::open(&path)
        .expect("database connection")
        .execute_batch(
            "CREATE TABLE kit_migration(module TEXT, version INTEGER, applied_at INTEGER, checksum TEXT, PRIMARY KEY(module, version));\
             INSERT INTO kit_migration VALUES ('old', 1, 0, 'old-checksum');",
        )
        .expect("prior migration state");
    let modules = [migration(
        "sample",
        1,
        "CREATE TABLE sample_old(value INTEGER);",
    )];
    let (pool, opened) = open_checked(&path, 2, &[&modules]).await.expect("upgrade");
    let backup = match opened {
        xd_store_kit::Opened::Upgraded { backup } => backup,
        xd_store_kit::Opened::Ready => panic!("older database must be upgraded"),
    };
    let copied = Connection::open(&backup).expect("backup");
    let integrity: String = copied
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity check");
    assert_eq!(integrity, "ok");
    let prior_module: String = copied
        .query_row("SELECT module FROM kit_migration", [], |row| row.get(0))
        .expect("migration table state in backup");
    assert_eq!(prior_module, "old");
    let version = pool
        .read(|connection| {
            Ok(connection.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))?)
        })
        .await
        .expect("upgraded version");
    assert_eq!(version, 2);
    let migrated: i64 = pool
        .read(|connection| {
            Ok(connection.query_row("SELECT count(*) FROM kit_migration", [], |row| row.get(0))?)
        })
        .await
        .expect("migrations");
    assert_eq!(migrated, 2);
}

#[tokio::test]
async fn ac2_failed_upgrade_restores_backup_and_returns_upgrade_error() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    database(&path, 1);
    let modules = [migration(
        "sample",
        1,
        "CREATE TABLE sample_new(value INTEGER); NOT SQL;",
    )];
    let error = open_checked(&path, 2, &[&modules])
        .await
        .err()
        .expect("migration must fail");
    assert_eq!(error.code(), "store.upgrade_failed");
    assert!(
        error
            .to_string()
            .starts_with("store.upgrade_failed: store.failed:")
    );
    let backup = std::fs::read_dir(dir.path().join("backups"))
        .expect("backups")
        .next()
        .expect("one backup")
        .expect("backup entry")
        .path();
    assert_eq!(
        std::fs::read(&path).expect("restored file"),
        std::fs::read(backup).expect("backup file")
    );
}

#[tokio::test]
async fn a_current_database_is_ready_without_a_backup() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    database(&path, 2);
    let (pool, opened) = open_checked(&path, 2, &[])
        .await
        .expect("open current database");
    assert_eq!(opened, xd_store_kit::Opened::Ready);
    assert!(!dir.path().join("backups").exists());
    assert_eq!(
        pool.read(|connection| Ok(
            connection.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))?
        ))
        .await
        .expect("current version"),
        2
    );
}

#[tokio::test]
async fn a_new_database_is_created_and_backed_up_before_initial_migrations() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    let (pool, opened) = open_checked(&path, 1, &[]).await.expect("initial upgrade");
    assert!(matches!(opened, xd_store_kit::Opened::Upgraded { .. }));
    assert!(path.exists());
    assert_eq!(
        pool.read(|connection| Ok(
            connection.query_row("PRAGMA user_version", [], |row| row.get::<_, u32>(0))?
        ))
        .await
        .expect("initial version"),
        1
    );
}

#[tokio::test]
async fn only_the_three_most_recent_engine_backups_are_kept() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    database(&path, 1);
    let backups = dir.path().join("backups");
    std::fs::create_dir_all(&backups).expect("backup dir");
    for index in 1..=3 {
        std::fs::write(backups.join(format!("engine-0-{index}.db")), "old backup")
            .expect("old backup");
    }
    std::fs::write(backups.join("notes.txt"), "keep this file").expect("unrelated file");
    let modules = [migration(
        "sample",
        1,
        "CREATE TABLE sample_data(value INTEGER);",
    )];
    open_checked(&path, 2, &[&modules]).await.expect("upgrade");
    let files = std::fs::read_dir(backups)
        .expect("backup list")
        .map(|entry| entry.expect("backup entry").file_name())
        .collect::<Vec<_>>();
    assert_eq!(files.len(), 4);
    assert!(files.iter().any(|name| name == "notes.txt"));
}

#[tokio::test]
async fn ac3_newer_database_is_unchanged() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("engine.db");
    database(&path, 3);
    let before = std::fs::read(&path).expect("original database");
    let error = open_checked(&path, 2, &[])
        .await
        .err()
        .expect("newer database must be refused");
    assert_eq!(
        error,
        StoreError::Newer {
            found: 3,
            supported: 2,
        }
    );
    assert_eq!(
        std::fs::read(path).expect("database remains unchanged"),
        before
    );
}
