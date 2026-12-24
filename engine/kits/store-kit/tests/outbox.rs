use std::sync::{Arc, Mutex};
use std::time::Duration;

use tempfile::TempDir;
use tokio::sync::watch;
use tokio::time::Instant;
use xd_core::control::{Event, Stop};
use xd_store_kit::{Pool, StoreError, StoredEvent, append, listen, open, prepare, stored_events};

fn completed(id: &str) -> Event {
    Event::Completed { id: id.into() }
}

async fn fresh() -> (TempDir, Pool) {
    let dir = TempDir::new().expect("temp dir");
    let pool = open(&dir.path().join("xd.db")).await.expect("open");
    prepare(&pool).await.expect("prepare");
    (dir, pool)
}

async fn add(pool: &Pool, event: Event) -> i64 {
    pool.write(move |tx| append(tx, &event))
        .await
        .expect("append")
}

async fn count(pool: &Pool, sql: &'static str) -> i64 {
    pool.read(move |c| Ok(c.query_row(sql, [], |r| r.get(0))?))
        .await
        .expect("count")
}

type Tries = Arc<Mutex<Vec<(StoredEvent, Instant)>>>;

/// One handler for every test: it records each call, fails the first `fail` calls, stops the
/// listener at call number `stop_at`, and may drop the cursor table at the first call.
struct Script {
    fail: usize,
    stop_at: usize,
    sabotage: Option<Pool>,
}

impl Script {
    const fn ok(stop_at: usize) -> Self {
        Self {
            fail: 0,
            stop_at,
            sabotage: None,
        }
    }
}

/// Run a listener with `script`; returns every call it saw and the pool it used.
async fn run(pool: &Pool, name: &'static str, script: Script) -> Vec<(StoredEvent, Instant)> {
    let (sender, receiver) = watch::channel(false);
    let tries: Tries = Tries::default();
    let log = Arc::clone(&tries);
    let handle = async move |event: StoredEvent| {
        let calls = {
            let mut all = log.lock().unwrap();
            all.push((event, Instant::now()));
            all.len()
        };
        if let (1, Some(pool)) = (calls, &script.sabotage) {
            pool.write(|tx| Ok(tx.execute_batch("DROP TABLE kit_cursor")?))
                .await?;
        }
        if calls == script.stop_at {
            sender.send(true).unwrap();
        }
        if calls <= script.fail {
            return Err(StoreError::Busy);
        }
        Ok(())
    };
    listen(pool.clone(), name, handle, Stop(receiver)).await;
    std::mem::take(&mut *tries.lock().unwrap())
}

/// A listener that is never called, stopped after `after`.
async fn run_idle(pool: &Pool, after: Duration) {
    let (sender, receiver) = watch::channel(false);
    let handle = async |_: StoredEvent| Ok(());
    let stopping = async {
        tokio::time::sleep(after).await;
        sender.send(true).unwrap();
    };
    tokio::join!(
        listen(pool.clone(), "idle", handle, Stop(receiver)),
        stopping
    );
}

#[tokio::test]
async fn ac1_an_event_committed_before_a_crash_is_delivered_after_restart() {
    let (dir, pool) = fresh().await;
    add(&pool, completed("dl_1")).await;
    drop(pool);
    let pool = open(&dir.path().join("xd.db")).await.unwrap();
    prepare(&pool).await.unwrap();
    let seen = run(&pool, "library", Script::ok(1)).await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0.event, completed("dl_1"));
}

#[tokio::test]
async fn ac2_a_handled_event_is_not_sent_again() {
    let (_dir, pool) = fresh().await;
    for n in 1..=9 {
        add(&pool, completed(&format!("dl_{n}"))).await;
    }
    let first = run(&pool, "library", Script::ok(7)).await;
    assert_eq!(first.last().unwrap().0.id, 7);
    let second = run(&pool, "library", Script::ok(1)).await;
    assert_eq!(second[0].0.id, 8);
}

#[tokio::test]
async fn a_listener_has_its_own_number() {
    let (_dir, pool) = fresh().await;
    add(&pool, completed("dl_1")).await;
    run(&pool, "library", Script::ok(1)).await;
    let other = run(&pool, "webhook", Script::ok(1)).await;
    assert_eq!(other[0].0.id, 1);
}

#[tokio::test]
async fn ac3_a_rolled_back_change_leaves_no_event() {
    let (_dir, pool) = fresh().await;
    let result = pool
        .write(|tx| {
            append(tx, &completed("dl_1"))?;
            Err::<(), _>(StoreError::Busy)
        })
        .await;
    assert_eq!(result, Err(StoreError::Busy));
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM kit_event").await, 0);
}

#[tokio::test]
async fn append_returns_growing_numbers_and_the_time() {
    let (_dir, pool) = fresh().await;
    let one = add(&pool, completed("dl_1")).await;
    let two = add(&pool, completed("dl_2")).await;
    assert_eq!((one, two), (1, 2));
    let seen = run(&pool, "library", Script::ok(2)).await;
    assert!(seen[0].0.at > 1_700_000_000_000);
}

#[tokio::test]
async fn a_waiting_listener_is_woken_by_a_commit() {
    let (_dir, pool) = fresh().await;
    let writer = pool.clone();
    let listening = run(&pool, "library", Script::ok(1));
    let writing = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        add(&writer, completed("dl_late")).await;
    };
    let (seen, ()) = tokio::join!(listening, writing);
    assert_eq!(seen[0].0.event, completed("dl_late"));
}

#[tokio::test]
async fn a_listener_that_is_told_to_stop_while_idle_returns() {
    let (_dir, pool) = fresh().await;
    run_idle(&pool, Duration::from_millis(50)).await;
}

#[tokio::test(start_paused = true)]
async fn a_failing_listener_is_tried_again_and_later_events_wait() {
    let (_dir, pool) = fresh().await;
    add(&pool, completed("dl_1")).await;
    add(&pool, completed("dl_2")).await;
    let script = Script {
        fail: 3,
        stop_at: 4,
        sabotage: None,
    };
    let all = run(&pool, "library", script).await;
    let ids: Vec<i64> = all.iter().map(|t| t.0.id).collect();
    assert_eq!(ids, [1, 1, 1, 1]);
    let gaps: Vec<u64> = all
        .windows(2)
        .map(|w| (w[1].1 - w[0].1).as_secs())
        .collect();
    assert_eq!(gaps, [1, 2, 4]);
}

#[tokio::test(start_paused = true)]
async fn a_stop_during_the_pause_ends_the_listener() {
    let (_dir, pool) = fresh().await;
    add(&pool, completed("dl_1")).await;
    let script = Script {
        fail: usize::MAX,
        stop_at: 1,
        sabotage: None,
    };
    let started = Instant::now();
    run(&pool, "library", script).await;
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn an_event_that_cannot_be_read_is_retried_not_skipped() {
    let (_dir, pool) = fresh().await;
    pool.write(|tx| {
        tx.execute("INSERT INTO kit_event(at, json) VALUES (1, 'nonsense')", [])?;
        Ok(())
    })
    .await
    .unwrap();
    run_idle(&pool, Duration::from_secs(10)).await;
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM kit_cursor").await, 0);
}

#[tokio::test(start_paused = true)]
async fn a_store_that_is_not_prepared_is_retried_until_stop() {
    let dir = TempDir::new().unwrap();
    let pool = open(&dir.path().join("xd.db")).await.unwrap();
    run_idle(&pool, Duration::from_secs(10)).await;
}

#[tokio::test(start_paused = true)]
async fn a_cursor_that_cannot_be_saved_is_an_error_and_the_event_comes_again() {
    let (_dir, pool) = fresh().await;
    add(&pool, completed("dl_1")).await;
    let script = Script {
        fail: 0,
        stop_at: 1,
        sabotage: Some(pool.clone()),
    };
    let all = run(&pool, "library", script).await;
    assert_eq!(all.len(), 1);
}

#[tokio::test]
async fn events_older_than_thirty_days_are_deleted_at_start() {
    let (_dir, pool) = fresh().await;
    let day: i64 = 24 * 60 * 60 * 1000;
    pool.write(move |tx| {
        let now: i64 = tx.query_row(
            "SELECT CAST(strftime('%s','now') AS INTEGER) * 1000",
            [],
            |r| r.get(0),
        )?;
        for (age, name) in [(31, "old"), (29, "young")] {
            let json = format!("{{\"kind\":\"completed\",\"id\":\"{name}\"}}");
            let at = now - age * day;
            tx.execute(
                &format!("INSERT INTO kit_event(at, json) VALUES ({at}, '{json}')"),
                [],
            )?;
        }
        Ok(())
    })
    .await
    .unwrap();
    prepare(&pool).await.unwrap();
    assert_eq!(count(&pool, "SELECT COUNT(*) FROM kit_event").await, 1);
}

#[tokio::test]
async fn a_store_written_by_a_newer_version_is_refused_at_start() {
    let (_dir, pool) = fresh().await;
    pool.write(|tx| {
        tx.execute(
            "INSERT INTO kit_migration(module, version) VALUES ('kit', 5)",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let error = prepare(&pool).await.unwrap_err();
    assert_eq!(error.code(), "store.newer");
}

#[tokio::test]
async fn stored_events_come_back_oldest_first_with_their_numbers() {
    let (_dir, pool) = fresh().await;
    assert!(stored_events(&pool).await.expect("empty").is_empty());
    let first = add(&pool, completed("a")).await;
    let second = add(&pool, completed("b")).await;
    let all = stored_events(&pool).await.expect("all");
    let seen: Vec<_> = all.iter().map(|e| (e.id, e.event.clone())).collect();
    assert_eq!(seen, [(first, completed("a")), (second, completed("b"))]);
}

#[tokio::test]
async fn an_unreadable_event_or_an_unprepared_store_is_an_error() {
    let (_dir, pool) = fresh().await;
    add(&pool, completed("a")).await;
    pool.write(|tx| {
        tx.execute("UPDATE kit_event SET json = '{'", [])?;
        Ok(())
    })
    .await
    .expect("damage");
    let error = stored_events(&pool).await.expect_err("damaged event");
    assert_eq!(error.code(), "store.failed");
    let dir = TempDir::new().expect("temp dir");
    let bare = open(&dir.path().join("bare.db")).await.expect("open");
    assert!(stored_events(&bare).await.is_err());
}
