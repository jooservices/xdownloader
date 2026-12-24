use std::fs;
use std::path::Path;

use rusqlite::Connection;
use tempfile::TempDir;
use xd_store_kit::{
    Pool, Saved, StoreError, copy, find, list, open, restore, restore_file, snapshot, verify,
    verify_file,
};

async fn pool_with(dir: &Path, rows: &[&str]) -> Pool {
    let pool = open(&dir.join("engine.db")).await.expect("pool");
    pool.write(|tx| {
        tx.execute_batch("CREATE TABLE list_item(name TEXT);")?;
        Ok(())
    })
    .await
    .expect("table");
    for row in rows {
        let row = (*row).to_string();
        pool.write(move |tx| {
            tx.execute("INSERT INTO list_item VALUES (?1)", [row])?;
            Ok(())
        })
        .await
        .expect("row");
    }
    pool
}

async fn names(pool: &Pool) -> Vec<String> {
    pool.read(|connection| {
        let mut statement = connection.prepare("SELECT name FROM list_item ORDER BY name")?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<Vec<String>, _>>()?)
    })
    .await
    .expect("names")
}

fn files(folder: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(folder)
        .expect("folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    all.sort();
    all
}

#[tokio::test]
async fn ac2_the_eighth_copy_is_verified_and_the_oldest_is_gone() {
    let dir = TempDir::new().expect("dir");
    let pool = pool_with(dir.path(), &["a", "b"]).await;
    let folder = dir.path().join("backups");
    let mut made = Vec::new();
    for _ in 0..8 {
        made.push(snapshot(&pool, &folder, 7).await.expect("snapshot"));
    }
    assert_eq!(files(&folder).len(), 7);
    assert!(!made[0].exists());
    assert!(made[7].exists());
    let newest = Connection::open(&made[7]).expect("copy");
    let integrity: String = newest
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .expect("integrity");
    assert_eq!(integrity, "ok");
    let rows: i64 = newest
        .query_row("SELECT count(*) FROM list_item", [], |row| row.get(0))
        .expect("rows");
    assert_eq!(rows, 2);
}

#[tokio::test]
async fn a_copy_is_listed_with_its_kind_size_and_time() {
    let dir = TempDir::new().expect("dir");
    let pool = pool_with(dir.path(), &["a"]).await;
    let folder = dir.path().join("backups");
    assert_eq!(list(&folder).expect("empty"), Vec::<Saved>::new());
    let first = copy(&pool, &folder, 7, true).await.expect("auto");
    let second = copy(&pool, &folder, 7, false).await.expect("manual");
    assert!(first.automatic && !second.automatic);
    assert!(first.bytes > 0);
    assert!(first.created_at > 1_600_000_000_000);
    let all = list(&folder).expect("list");
    assert_eq!(all.len(), 2);
    assert!(all[0].created_at >= all[1].created_at);
    assert_eq!(find(&folder, &second.id).expect("find"), Some(second));
    assert_eq!(find(&folder, "list-1-a").expect("find"), None);
    assert_eq!(find(&folder, "../x").expect("find"), None);
}

#[tokio::test]
async fn names_that_are_not_copies_are_not_listed() {
    let dir = TempDir::new().expect("dir");
    let folder = dir.path().join("backups");
    fs::create_dir_all(&folder).expect("folder");
    for name in [
        "engine-1-2.db",
        "list-5-x.db",
        "list-5.db",
        "list-x-a.db",
        "list-5-a.txt",
    ] {
        fs::write(folder.join(name), "x").expect("file");
    }
    assert!(list(&folder).expect("list").is_empty());
}

#[test]
fn a_folder_that_is_a_file_cannot_be_listed() {
    let dir = TempDir::new().expect("dir");
    let file = dir.path().join("file");
    fs::write(&file, "x").expect("file");
    assert!(matches!(list(&file), Err(StoreError::Sql(_))));
}

#[tokio::test]
async fn two_copies_in_the_same_millisecond_get_two_names() {
    let dir = TempDir::new().expect("dir");
    let pool = pool_with(dir.path(), &[]).await;
    let folder = dir.path().join("backups");
    for _ in 0..20 {
        copy(&pool, &folder, 100, true).await.expect("copy");
    }
    assert_eq!(files(&folder).len(), 20);
}

#[tokio::test]
async fn a_folder_that_is_a_file_cannot_get_a_copy() {
    let dir = TempDir::new().expect("dir");
    let pool = pool_with(dir.path(), &[]).await;
    let file = dir.path().join("not-a-folder");
    fs::write(&file, "x").expect("file");
    assert!(snapshot(&pool, &file, 7).await.is_err());
}

#[tokio::test]
async fn an_old_copy_that_cannot_be_removed_is_an_error() {
    let dir = TempDir::new().expect("dir");
    let pool = pool_with(dir.path(), &[]).await;
    let folder = dir.path().join("backups");
    fs::create_dir_all(folder.join("list-1-a.db")).expect("a folder with the name of a copy");
    let error = snapshot(&pool, &folder, 1)
        .await
        .expect_err("cannot remove");
    assert_eq!(error.code(), "store.failed");
}

#[test]
fn a_full_disk_is_disk_full() {
    let error = std::io::Error::from(std::io::ErrorKind::StorageFull);
    assert_eq!(xd_store_kit::io_error(error), StoreError::Full);
    let other = std::io::Error::other("x");
    assert!(matches!(xd_store_kit::io_error(other), StoreError::Sql(_)));
}

#[tokio::test]
async fn a_healthy_database_is_verified_and_overwritten_bytes_are_found() {
    let dir = TempDir::new().expect("dir");
    let pool = pool_with(dir.path(), &["a"]).await;
    verify(&pool).await.expect("healthy");
    let folder = dir.path().join("backups");
    let saved = copy(&pool, &folder, 7, true).await.expect("copy");
    let path = folder.join(format!("{}.db", saved.id));
    verify_file(&path).expect("healthy copy");
    let broken = dir.path().join("broken.db");
    fs::write(&broken, vec![7u8; 4096]).expect("broken");
    assert!(matches!(verify_file(&broken), Err(StoreError::Damaged(_))));
    assert!(verify_file(&dir.path().join("missing.db")).is_err());
}

#[tokio::test]
async fn a_damaged_database_does_not_open_and_a_copy_brings_it_back_in_place() {
    let dir = TempDir::new().expect("dir");
    let db = dir.path().join("engine.db");
    let folder = dir.path().join("backups");
    {
        let pool = pool_with(dir.path(), &["keep", "me"]).await;
        copy(&pool, &folder, 7, true).await.expect("copy");
    }
    fs::write(&db, vec![9u8; 8192]).expect("overwrite");
    let _ = fs::remove_file(dir.path().join("engine.db-wal"));
    let _ = fs::remove_file(dir.path().join("engine.db-shm"));
    let error = open(&db).await.err().expect("damaged");
    assert_eq!(error.code(), "store.damaged");
    let saved = list(&folder).expect("list").remove(0);
    restore_file(&db, &folder.join(format!("{}.db", saved.id))).expect("restore");
    assert!(dir.path().join("engine.db.damaged").exists());
    let pool = open(&db).await.expect("opens again");
    verify(&pool).await.expect("healthy");
    assert_eq!(names(&pool).await, ["keep", "me"]);
}

#[tokio::test]
async fn a_restore_into_a_running_pool_replaces_the_list() {
    let dir = TempDir::new().expect("dir");
    let pool = pool_with(dir.path(), &["old"]).await;
    let folder = dir.path().join("backups");
    let saved = copy(&pool, &folder, 7, true).await.expect("copy");
    pool.write(|tx| {
        tx.execute("INSERT INTO list_item VALUES ('new')", [])?;
        Ok(())
    })
    .await
    .expect("insert");
    assert_eq!(names(&pool).await, ["new", "old"]);
    restore(&pool, &saved.path(&folder)).await.expect("restore");
    assert_eq!(names(&pool).await, ["old"]);
    pool.write(|tx| {
        tx.execute("INSERT INTO list_item VALUES ('after')", [])?;
        Ok(())
    })
    .await
    .expect("still writable");
    assert_eq!(names(&pool).await, ["after", "old"]);
}

#[tokio::test]
async fn a_copy_that_is_not_good_is_never_restored() {
    let dir = TempDir::new().expect("dir");
    let pool = pool_with(dir.path(), &["old"]).await;
    let broken = dir.path().join("broken.db");
    fs::write(&broken, vec![7u8; 4096]).expect("broken");
    assert!(restore(&pool, &broken).await.is_err());
    assert_eq!(names(&pool).await, ["old"]);
    let db = dir.path().join("engine.db");
    assert!(restore_file(&db, &broken).is_err());
    assert!(!dir.path().join("engine.db.damaged").exists());
}
