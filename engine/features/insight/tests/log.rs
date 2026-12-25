use tempfile::TempDir;
use xd_insight::store::log::{LIMIT, Page, note, note_at, read, since};
use xd_store_kit::Pool;

async fn pool() -> (TempDir, Pool) {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open");
    xd_insight::prepare(&pool).await.expect("prepare");
    (dir, pool)
}

async fn all(pool: &Pool, download: &str) -> Vec<xd_insight::store::log::Entry> {
    let mut items = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let Page { items: more, next } =
            read(pool, download, cursor.as_deref()).await.expect("read");
        items.extend(more);
        match next {
            Some(next) => cursor = Some(next),
            None => return items,
        }
    }
}

#[tokio::test]
async fn secrets_in_a_link_are_hidden_ac1() {
    let (_dir, pool) = pool().await;
    let values = [("link", "https://a.com/x?token=TOKEN".to_string())];
    note(&pool, "dl_1", "source.failed", &values)
        .await
        .expect("note");
    let items = all(&pool, "dl_1").await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].code, "source.failed");
    let shown = format!("{:?}", items[0]);
    assert!(!shown.contains("TOKEN"), "{shown}");
    assert_eq!(items[0].values["link"], "https://a.com/…");
}

#[tokio::test]
async fn a_text_with_a_link_is_hidden_and_other_values_stay() {
    let (_dir, pool) = pool().await;
    let values = [
        (
            "why",
            "failed at https://a.com/x?token=TOKEN today".to_string(),
        ),
        ("tries", "3".to_string()),
    ];
    note(&pool, "dl_1", "try.failed", &values)
        .await
        .expect("note");
    let items = all(&pool, "dl_1").await;
    assert!(!format!("{items:?}").contains("TOKEN"));
    assert_eq!(items[0].values["tries"], "3");
}

#[tokio::test]
async fn the_oldest_entry_goes_first_ac2() {
    let (_dir, pool) = pool().await;
    for n in 0..LIMIT {
        note(&pool, "dl_1", &format!("c.{n}"), &[])
            .await
            .expect("note");
    }
    assert_eq!(all(&pool, "dl_1").await.len(), 1000);
    note(&pool, "dl_1", "c.new", &[]).await.expect("note");
    let items = all(&pool, "dl_1").await;
    assert_eq!(items.len(), 1000);
    assert_eq!(items[0].code, "c.1");
    assert_eq!(items[999].code, "c.new");
}

#[tokio::test]
async fn another_download_keeps_its_own_entries() {
    let (_dir, pool) = pool().await;
    note(&pool, "dl_2", "other", &[]).await.expect("note");
    for n in 0..=LIMIT {
        note(&pool, "dl_1", &format!("c.{n}"), &[])
            .await
            .expect("note");
    }
    assert_eq!(all(&pool, "dl_2").await.len(), 1);
}

#[tokio::test]
async fn equal_entries_within_ten_seconds_are_one_with_a_count() {
    let (_dir, pool) = pool().await;
    let v = [("n", "1".to_string())];
    note_at(&pool, "dl_1", "try.failed", &v, 1_000)
        .await
        .expect("1");
    note_at(&pool, "dl_1", "try.failed", &v, 6_000)
        .await
        .expect("2");
    note_at(&pool, "dl_1", "try.failed", &v, 16_000)
        .await
        .expect("3");
    note_at(&pool, "dl_1", "try.failed", &v, 26_001)
        .await
        .expect("4");
    let items = all(&pool, "dl_1").await;
    let counts: Vec<i64> = items.iter().map(|e| e.count).collect();
    assert_eq!(counts, [3, 1]);
    assert_eq!(items[0].at, 16_000);
}

#[tokio::test]
async fn different_codes_or_values_are_not_merged() {
    let (_dir, pool) = pool().await;
    note_at(&pool, "dl_1", "a", &[("n", "1".into())], 1)
        .await
        .expect("1");
    note_at(&pool, "dl_1", "a", &[("n", "2".into())], 2)
        .await
        .expect("2");
    note_at(&pool, "dl_1", "b", &[("n", "2".into())], 3)
        .await
        .expect("3");
    note_at(&pool, "dl_2", "b", &[("n", "2".into())], 4)
        .await
        .expect("4");
    assert_eq!(all(&pool, "dl_1").await.len(), 3);
}

#[tokio::test]
async fn pages_follow_the_cursor_and_a_wrong_cursor_starts_again() {
    let (_dir, pool) = pool().await;
    for n in 0..150 {
        note(&pool, "dl_1", &format!("c.{n}"), &[])
            .await
            .expect("note");
    }
    let first = read(&pool, "dl_1", None).await.expect("first");
    assert_eq!(first.items.len(), 100);
    assert!(first.next.is_some());
    let again = read(&pool, "dl_1", Some("junk")).await.expect("junk");
    assert_eq!(again.items.len(), 100);
    assert_eq!(all(&pool, "dl_1").await.len(), 150);
    assert!(
        read(&pool, "none", None)
            .await
            .expect("none")
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn a_row_with_broken_values_is_reported_as_damaged() {
    let (_dir, pool) = pool().await;
    pool.write(|tx| {
        tx.execute(
            "INSERT INTO insight_log(download_id, at, code, values_json, count) VALUES ('d', 1, 'c', 'x', 1)",
            [],
        )?;
        Ok(())
    })
    .await
    .expect("insert");
    let error = read(&pool, "d", None).await.expect_err("damaged");
    assert_eq!(error.code(), "store.damaged");
}

#[tokio::test]
async fn a_store_without_the_table_fails() {
    let dir = TempDir::new().expect("temp dir");
    let pool = xd_store_kit::open(&dir.path().join("xd.db"))
        .await
        .expect("open");
    let error = note(&pool, "d", "c", &[]).await.expect_err("no table");
    assert_eq!(error.code(), "store.failed");
    assert!(read(&pool, "d", None).await.is_err());
}

#[tokio::test]
async fn a_row_with_a_wrong_type_is_reported_as_failed() {
    let (_dir, pool) = pool().await;
    pool.write(|tx| {
        tx.execute(
            "INSERT INTO insight_log(download_id, at, code, values_json, count) VALUES ('d', 'x', 'c', '{}', 1)",
            [],
        )?;
        Ok(())
    })
    .await
    .expect("insert");
    let error = read(&pool, "d", None).await.expect_err("wrong type");
    assert_eq!(error.code(), "store.failed");
    let error = since(&pool, 0, 10).await.expect_err("wrong type");
    assert_eq!(error.code(), "store.failed");
}

#[tokio::test]
async fn a_row_with_unreadable_values_is_damaged_when_read_by_time() {
    let (_dir, pool) = pool().await;
    pool.write(|tx| {
        tx.execute(
            "INSERT INTO insight_log(download_id, at, code, values_json, count) VALUES ('d', 5, 'c', 'no', 1)",
            [],
        )?;
        Ok(())
    })
    .await
    .expect("insert");
    let error = since(&pool, 0, 10).await.expect_err("damaged");
    assert_eq!(error.code(), "store.damaged");
}

async fn refuse(pool: &Pool, event: &str) {
    let sql = format!(
        "CREATE TRIGGER refuse BEFORE {event} ON insight_log BEGIN SELECT RAISE(ABORT, 'no'); END"
    );
    pool.write(move |tx| {
        tx.execute(&sql, [])?;
        Ok(())
    })
    .await
    .expect("trigger");
}

const SEED: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 1000) \
    INSERT INTO insight_log(download_id, at, code, values_json, count) \
    SELECT 'd', 1, 'c' || i, '{}', 1 FROM n";

#[tokio::test]
async fn each_failing_statement_of_a_note_is_reported() {
    for (event, seed) in [
        ("INSERT", "SELECT 1"),
        (
            "UPDATE",
            "INSERT INTO insight_log VALUES (1, 'd', 1, 'c', '{}', 1)",
        ),
        ("DELETE", SEED),
    ] {
        let (_dir, pool) = pool().await;
        pool.write(move |tx| {
            tx.execute_batch(seed)?;
            Ok(())
        })
        .await
        .expect("seed");
        refuse(&pool, event).await;
        let error = note_at(&pool, "d", "c", &[], 2).await.expect_err(event);
        assert_eq!(error.code(), "store.failed", "{event}");
    }
}
