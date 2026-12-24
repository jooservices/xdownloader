//! The table `automation_seen` and its migration.

use tempfile::TempDir;
use xd_feature_automation::prepare;
use xd_store_kit::open;

#[tokio::test]
async fn prepare_creates_the_table_once_and_a_pair_is_unique() {
    let dir = TempDir::new().unwrap();
    let pool = open(&dir.path().join("engine.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    prepare(&pool).await.unwrap();
    let rows = pool
        .write(|tx| {
            let sql = "INSERT INTO automation_seen(subscription, item) VALUES ('s', 'a')";
            tx.execute(sql, [])?;
            Ok(tx.execute(sql, []).is_err())
        })
        .await
        .unwrap();
    assert!(rows);
}
