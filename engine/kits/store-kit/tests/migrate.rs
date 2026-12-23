use std::path::PathBuf;

use rusqlite::params;
use tempfile::TempDir;
use xd_store_kit::{Migration, Pool, StoreError, migrate, open};

const fn mig(module: &'static str, version: u32, sql: &'static str) -> Migration {
    Migration {
        module,
        version,
        sql,
    }
}

async fn fresh() -> (TempDir, Pool) {
    let dir = TempDir::new().expect("temp dir");
    let pool = open(&dir.path().join("xd.db")).await.expect("open");
    (dir, pool)
}

async fn count(pool: &Pool, sql: &'static str) -> i64 {
    pool.read(move |c| Ok(c.query_row(sql, [], |r| r.get(0))?))
        .await
        .expect("count")
}

fn module_a() -> Vec<Migration> {
    vec![
        mig("a", 1, "CREATE TABLE a_one(x INTEGER);"),
        mig(
            "a",
            2,
            "CREATE TABLE a_two(y INTEGER); INSERT INTO a_one VALUES (1);",
        ),
    ]
}

fn module_b() -> Vec<Migration> {
    vec![mig("b", 1, "CREATE TABLE b_one(x INTEGER);")]
}

#[tokio::test]
async fn ac1_two_modules_run_once_and_in_order() {
    let (_dir, pool) = fresh().await;
    let (a, b) = (module_a(), module_b());
    for _ in 0..2 {
        assert_eq!(migrate(&pool, "a", &a).await.unwrap(), 2);
        assert_eq!(migrate(&pool, "b", &b).await.unwrap(), 1);
    }
    assert_eq!(count(&pool, "SELECT count(*) FROM kit_migration").await, 3);
    assert_eq!(count(&pool, "SELECT count(*) FROM a_one").await, 1);
    let order = pool
        .read(|c| {
            let mut s = c.prepare("SELECT module || version FROM kit_migration ORDER BY rowid")?;
            let rows = s.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .await
        .unwrap();
    assert_eq!(order, ["a1", "a2", "b1"]);
}

#[tokio::test]
async fn migrations_are_run_in_version_order_whatever_the_slice_order() {
    let (_dir, pool) = fresh().await;
    let mut a = module_a();
    a.reverse();
    assert_eq!(migrate(&pool, "a", &a).await.unwrap(), 2);
}

#[tokio::test]
async fn migrations_of_other_modules_in_the_slice_are_skipped() {
    let (_dir, pool) = fresh().await;
    let mut all = module_a();
    all.extend(module_b());
    assert_eq!(migrate(&pool, "a", &all).await.unwrap(), 2);
    assert_eq!(migrate(&pool, "b", &all).await.unwrap(), 1);
}

#[tokio::test]
async fn a_module_without_migrations_reaches_version_zero() {
    let (_dir, pool) = fresh().await;
    assert_eq!(migrate(&pool, "a", &[]).await.unwrap(), 0);
}

#[tokio::test]
async fn ac2_failed_migration_keeps_nothing_and_other_module_works() {
    let (_dir, pool) = fresh().await;
    let mut a = module_a();
    a[1] = mig("a", 2, "CREATE TABLE a_two(y INTEGER); NOT SQL AT ALL;");
    let err = migrate(&pool, "a", &a).await.unwrap_err();
    assert!(matches!(err, StoreError::Sql(_)), "{err:?}");
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM sqlite_master WHERE name = 'a_two'"
        )
        .await,
        0
    );
    assert_eq!(migrate(&pool, "b", &module_b()).await.unwrap(), 1);
}

#[tokio::test]
async fn ac3_table_without_the_module_prefix_is_refused() {
    let (_dir, pool) = fresh().await;
    let a = [mig("a", 1, "CREATE TABLE files(x INTEGER);")];
    let err = migrate(&pool, "a", &a).await.unwrap_err();
    assert_eq!(err, StoreError::Sql("files must start with a_".into()));
    assert_eq!(
        count(
            &pool,
            "SELECT count(*) FROM sqlite_master WHERE name = 'files'"
        )
        .await,
        0
    );
}

#[tokio::test]
async fn autoincrement_does_not_trip_the_prefix_check() {
    let (_dir, pool) = fresh().await;
    let a = [mig(
        "a",
        1,
        "CREATE TABLE a_t(id INTEGER PRIMARY KEY AUTOINCREMENT);",
    )];
    assert_eq!(migrate(&pool, "a", &a).await.unwrap(), 1);
}

#[tokio::test]
async fn a_database_from_a_newer_version_is_refused() {
    let (_dir, pool) = fresh().await;
    migrate(&pool, "a", &module_a()).await.unwrap();
    let err = migrate(&pool, "a", &module_a()[..1]).await.unwrap_err();
    assert_eq!(
        err,
        StoreError::Newer {
            found: 2,
            supported: 1
        }
    );
}

#[tokio::test]
async fn open_sets_the_pool_settings() {
    let (_dir, pool) = fresh().await;
    let pragma = |name: &'static str| {
        let pool = pool.clone();
        async move {
            pool.read(move |c| {
                Ok(c.query_row(&format!("PRAGMA {name}"), [], |r| r.get::<_, i64>(0))?)
            })
            .await
            .unwrap()
        }
    };
    assert_eq!(pragma("foreign_keys").await, 1);
    assert_eq!(pragma("synchronous").await, 2);
    assert_eq!(pragma("busy_timeout").await, 5000);
    let mode: String = pool
        .read(|c| Ok(c.query_row("PRAGMA journal_mode", [], |r| r.get(0))?))
        .await
        .unwrap();
    assert_eq!(mode, "wal");
}

#[tokio::test]
async fn write_commits_and_a_failing_write_rolls_back() {
    let (_dir, pool) = fresh().await;
    pool.write(|tx| Ok(tx.execute_batch("CREATE TABLE kit_t(x INTEGER)")?))
        .await
        .unwrap();
    let failed: Result<(), StoreError> = pool
        .write(|tx| {
            tx.execute("INSERT INTO kit_t VALUES (?1)", params![1])?;
            Err(StoreError::Busy)
        })
        .await;
    assert_eq!(failed, Err(StoreError::Busy));
    assert_eq!(count(&pool, "SELECT count(*) FROM kit_t").await, 0);
    pool.write(|tx| Ok(tx.execute("INSERT INTO kit_t VALUES (1)", [])?))
        .await
        .unwrap();
    assert_eq!(count(&pool, "SELECT count(*) FROM kit_t").await, 1);
}

#[tokio::test]
async fn a_panic_in_a_closure_is_an_error_and_the_pool_survives() {
    let (_dir, pool) = fresh().await;
    let w: Result<(), _> = pool.write(|_| panic!("boom")).await;
    assert!(matches!(w, Err(StoreError::Sql(_))));
    let r: Result<(), _> = pool.read(|_| panic!("boom")).await;
    assert!(matches!(r, Err(StoreError::Sql(_))));
    for _ in 0..8 {
        assert_eq!(count(&pool, "SELECT 1").await, 1);
    }
    pool.write(|_| Ok(())).await.unwrap();
}

#[tokio::test]
async fn open_refuses_a_file_that_is_not_a_database() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("bad.db");
    std::fs::write(&path, "this is not a sqlite file, ".repeat(100)).unwrap();
    let err = open(&path).await.err().expect("must fail");
    assert!(matches!(err, StoreError::Damaged(_)), "{err:?}");
}

#[tokio::test]
async fn open_fails_when_the_folder_does_not_exist() {
    let path: PathBuf = ["/", "no", "such", "folder", "x.db"].iter().collect();
    let err = open(&path).await.err().expect("must fail");
    assert!(matches!(err, StoreError::Sql(_)), "{err:?}");
}

#[tokio::test]
async fn a_foreign_kit_migration_table_is_an_error() {
    let (_dir, pool) = fresh().await;
    pool.write(|tx| Ok(tx.execute_batch("CREATE TABLE kit_migration(x INTEGER)")?))
        .await
        .unwrap();
    let err = migrate(&pool, "a", &module_a()).await.unwrap_err();
    assert!(matches!(err, StoreError::Sql(_)), "{err:?}");
}
