//! Regression tests for completion time (`finished_at`) and `remove_after_days` expiry (XDWL-552).
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::json;

use crate::rig::{Engine, Plan, Script};

const LINK: &str = "fake://host/a.bin";
const DAY: i64 = 86_400_000;
/// 2023-11-14T22:13:20.000Z.
const COMPLETED_AT: i64 = 1_700_000_000_000;
const COMPLETED_AT_RFC3339: &str = "2023-11-14T22:13:20.000Z";
/// 2023-11-13T22:13:20.000Z (one day before COMPLETED_AT).
const LEGACY_AT: i64 = COMPLETED_AT - DAY;
const LEGACY_AT_RFC3339: &str = "2023-11-13T22:13:20.000Z";

fn controlled_clock(initial: i64) -> (Arc<AtomicI64>, xd_runtime::Clock) {
    let now = Arc::new(AtomicI64::new(initial));
    let reader = now.clone();
    let clock: xd_runtime::Clock = Arc::new(move || reader.load(Ordering::SeqCst));
    (now, clock)
}

#[tokio::test]
async fn finished_at_is_completion_time_after_later_tidy_check_ac1() {
    let (now, clock) = controlled_clock(COMPLETED_AT);
    let script = Script::new(Plan::file(128));
    let engine = Engine::with_clock(&script, clock).await;

    let id = engine.add(LINK).await;
    let done = engine.until(&id, "completed").await;
    assert_eq!(
        done["finished_at"], COMPLETED_AT_RFC3339,
        "finished_at is available immediately on completion before tidy runs"
    );

    // Remove the file on disk so `presence == "gone"` proves the first tidy check at T + 2 days
    // ran to completion without any arbitrary wall-clock sleep.
    std::fs::remove_file(engine.folder().join("a.bin")).unwrap();
    now.store(COMPLETED_AT + 2 * DAY, Ordering::SeqCst);

    let mut stream = engine.listen().await;
    let (status, _) = engine.call("GET", "/downloads", None).await;
    assert_eq!(status, 200);
    tokio::time::timeout(Duration::from_secs(5), stream.until("\"kind\":\"changed\""))
        .await
        .expect("tidy check should emit Changed for the deleted file");

    let item = engine.item(&id).await;
    assert_eq!(item["presence"], "gone");
    assert_eq!(item["finished_at"], COMPLETED_AT_RFC3339);

    let (status, page) = engine.call("GET", "/downloads", None).await;
    assert_eq!(status, 200);
    assert_eq!(page["items"][0]["finished_at"], COMPLETED_AT_RFC3339);

    engine.end().await;
}

#[tokio::test]
async fn remove_after_days_clears_download_finished_two_days_ago_ac2() {
    let (now, clock) = controlled_clock(COMPLETED_AT);
    let script = Script::new(Plan::file(128));
    let engine = Engine::with_clock(&script, clock).await;

    let (status, body) = engine
        .call(
            "PATCH",
            "/modules/library/settings",
            Some(&json!({ "remove_after_days": 1 })),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    let old_id = engine.add(LINK).await;
    engine.until(&old_id, "completed").await;

    // Advance two days and finish a newer download so we verify only the old one is cleared.
    now.store(COMPLETED_AT + 2 * DAY, Ordering::SeqCst);
    let (status, fresh_body) = engine
        .call(
            "POST",
            "/downloads",
            Some(&json!({
                "url": "fake://host/b.bin",
                "desired_state": "running",
                "target": { "root": "downloads", "folder": "", "name": "b.bin" }
            })),
        )
        .await;
    assert_eq!(status, 201, "{fresh_body}");
    let fresh_id = fresh_body["id"].as_str().unwrap().to_owned();
    engine.until(&fresh_id, "completed").await;

    let mut stream = engine.listen().await;
    let (status, _) = engine.call("GET", "/downloads", None).await;
    assert_eq!(status, 200);

    tokio::time::timeout(Duration::from_secs(5), stream.until("\"kind\":\"removed\""))
        .await
        .expect("tidy check should remove the 2-day-old completed download");

    let (status, _) = engine
        .call("GET", &format!("/downloads/{old_id}"), None)
        .await;
    assert_eq!(status, 404);
    assert!(
        engine.folder().join("a.bin").is_file(),
        "the downloaded file must stay on disk"
    );
    let fresh = engine.item(&fresh_id).await;
    assert_eq!(fresh["state"], "completed");

    engine.end().await;
}

#[tokio::test]
async fn legacy_completed_download_falls_back_to_library_presence_finished_at() {
    let (now, clock) = controlled_clock(COMPLETED_AT);
    let script = Script::new(Plan::file(64));
    let engine = Engine::with_clock(&script, clock.clone()).await;

    let id = engine.add(LINK).await;
    engine.until(&id, "completed").await;
    let dir = engine.end().await;

    // Simulate a download completed before core_download.finished_at existed, with a stored
    // library_presence fallback timestamp.
    let pool = xd_store_kit::open(&dir.path().join("home").join("engine.db"))
        .await
        .unwrap();
    let row_id = id.clone();
    pool.write(move |tx| {
        tx.execute(
            "UPDATE core_download SET finished_at = NULL WHERE id = ?1",
            rusqlite::params![row_id],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO library_presence(download_id, presence, finished_at) \
             VALUES (?1, 'here', ?2)",
            rusqlite::params![row_id, LEGACY_AT],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    drop(pool);

    now.store(COMPLETED_AT + DAY, Ordering::SeqCst);
    let engine = Engine::with_clock_in(dir, &script, clock).await;
    let item = engine.item(&id).await;
    assert_eq!(item["finished_at"], LEGACY_AT_RFC3339);

    // Turning on remove_after_days=1 and triggering tidy at LEGACY_AT + 3 days expires it using
    // the library_presence fallback timestamp.
    let (status, body) = engine
        .call(
            "PATCH",
            "/modules/library/settings",
            Some(&json!({ "remove_after_days": 1 })),
        )
        .await;
    assert_eq!(status, 200, "{body}");

    now.store(LEGACY_AT + 3 * DAY, Ordering::SeqCst);
    let mut stream = engine.listen().await;
    let (status, _) = engine.call("GET", "/downloads", None).await;
    assert_eq!(status, 200);
    tokio::time::timeout(Duration::from_secs(5), stream.until("\"kind\":\"removed\""))
        .await
        .expect("legacy download should expire using library_presence fallback");

    let (status, _) = engine.call("GET", &format!("/downloads/{id}"), None).await;
    assert_eq!(status, 404);
    engine.end().await;
}
