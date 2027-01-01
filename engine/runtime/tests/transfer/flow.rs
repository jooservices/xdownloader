//! From the link to the file, with every way the transfer can go wrong.
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::json;
use tempfile::TempDir;
use xd_core::worker::DEFAULT_RANGE_REQUEST_SIZE;

use crate::rig::{Ending, Engine, Plan, Script, Setup, SourceKind, content};

const PIECE: u64 = 64 * 1024 * 1024;
type Edit = fn(&mut Plan);
const LINK: &str = "fake://host/a.bin";

#[tokio::test]
async fn a_file_is_loaded_and_gets_its_name() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    assert!(id.starts_with("dl_") && id.len() == 29, "{id}");
    let item = engine.until(&id, "completed").await;
    assert_eq!(
        (item["done"].as_u64(), item["failure"].is_null()),
        (Some(1000), true)
    );
    assert_eq!(item["size"].as_u64(), Some(1000));
    assert_eq!(engine.saved("a.bin"), content(1000));
    assert!(!engine.folder().join("a.bin.dang-tai").exists());
    let ranges = script.ranges();
    assert_eq!((ranges.len(), ranges[0].clone()), (1, 0..1000));
    let listed = engine.call("GET", "/downloads", None).await.1;
    assert_eq!(listed["total"], 1);
    engine.end().await;
}

#[tokio::test]
async fn the_progress_of_a_download_that_loads_reaches_the_event_stream_with_its_size() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((300, Ending::Hang)));
    let engine = Engine::start(&script).await;
    let mut stream = engine.listen().await;
    let id = engine.add(LINK).await;

    let text = stream.until("event: progress").await;
    let progress = text.split("event: progress\ndata: ").nth(1).unwrap();
    let line = progress.lines().next().unwrap();
    let items: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(
        (items[0]["id"].as_str(), items[0]["size"].as_u64()),
        (Some(id.as_str()), Some(1000))
    );
    engine.end().await;
}

#[tokio::test]
async fn the_target_of_a_download_chooses_its_folder_and_name() {
    let script = Script::new(Plan::file(100));
    let engine = Engine::start(&script).await;
    std::fs::create_dir_all(engine.folder().join("sub")).unwrap();
    let target = json!({"root": "downloads", "folder": "sub", "name": "own.bin"});
    let body = json!({"url": LINK, "desired_state": "running", "target": target});
    let (status, item) = engine.call("POST", "/downloads", Some(&body)).await;
    assert_eq!(status, 201, "{item}");
    let id = item["id"].as_str().unwrap();
    engine.until(id, "completed").await;
    assert_eq!(engine.saved("sub/own.bin"), content(100));
    assert!(!engine.folder().join("a.bin").exists());
    engine.end().await;
}

#[tokio::test]
async fn a_large_file_is_loaded_part_by_part() {
    let size = PIECE + 1000;
    let script = Script::new(Plan::file(size));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.until(&id, "completed").await;
    let ranges = script.ranges();
    assert!(ranges.len() > 2, "{ranges:?}");
    assert!(
        ranges
            .iter()
            .all(|range| range.end - range.start <= DEFAULT_RANGE_REQUEST_SIZE)
    );
    assert_eq!(
        ranges
            .iter()
            .map(|range| range.end - range.start)
            .sum::<u64>(),
        size
    );
    for (index, left) in ranges.iter().enumerate() {
        for right in ranges.iter().skip(index + 1) {
            assert!(
                left.end <= right.start || right.end <= left.start,
                "{left:?} overlaps {right:?}"
            );
        }
    }
    assert!(engine.saved("a.bin") == content(size));
    engine.end().await;
}

#[tokio::test]
async fn a_download_that_is_added_paused_waits_for_its_wish() {
    let script = Script::new(Plan::file(10));
    let engine = Engine::start(&script).await;
    let body = json!({"url": LINK, "desired_state": "paused"});
    let (_, item) = engine.call("POST", "/downloads", Some(&body)).await;
    let id = item["id"].as_str().unwrap();
    assert_eq!(item["state"], "paused");
    assert!(script.ranges().is_empty());
    assert_eq!(engine.wish(id, "running").await.0, 200);
    engine.until(id, "completed").await;
    let (status, again) = engine.wish(id, "running").await;
    assert_eq!(status, 403, "{again}");
    assert_eq!(again["values"]["code"], "download.completed");
    engine.end().await;
}

#[tokio::test]
async fn a_pause_keeps_what_was_written_and_resume_asks_for_the_rest() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((300, Ending::Hang)));
    let (engine, id) = Engine::paused_at(&script, 300).await;
    assert_eq!(engine.item(&id).await["done"], 300);
    script.change(|plan| plan.after = None);
    assert_eq!(engine.wish(&id, "running").await.0, 200);
    engine.until(&id, "completed").await;
    assert_eq!(script.ranges(), [0..1000, 300..1000]);
    assert_eq!(engine.saved("a.bin"), content(1000));
    engine.end().await;
}

#[tokio::test]
async fn a_cut_fails_with_its_code_and_resume_goes_on_from_the_mark() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((200, Ending::Cut)));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    let failed = engine.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "source.interrupted");
    assert_eq!(failed["done"], 200);
    script.change(|plan| plan.after = None);
    assert_eq!(engine.wish(&id, "running").await.0, 200);
    engine.until(&id, "completed").await;
    assert_eq!(script.ranges(), [0..1000, 200..1000]);
    assert_eq!(engine.saved("a.bin"), content(1000));
    engine.end().await;
}

#[tokio::test]
async fn the_mark_survives_a_restart_of_the_engine() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((200, Ending::Cut)));
    let first = Engine::start(&script).await;
    let id = first.add(LINK).await;
    first.until(&id, "failed").await;
    let dir = first.end().await;
    script.change(|plan| plan.after = None);
    let second = Engine::start_in(dir, &script, Setup::Normal).await;
    assert_eq!(second.item(&id).await["state"], "failed");
    assert_eq!(second.wish(&id, "running").await.0, 200);
    second.until(&id, "completed").await;
    assert_eq!(script.ranges(), [0..1000, 200..1000]);
    assert_eq!(second.saved("a.bin"), content(1000));
    second.end().await;
}

/// The engine publishes the file and ends before it can store that: the store refuses the state
/// `completed`, which leaves the disk and the store as a kill between the two does.
async fn ended_before_the_state_was_stored(script: &Arc<Script>) -> (TempDir, String) {
    let engine = Engine::start(script).await;
    let db = engine.dir.path().join("home").join("engine.db");
    let store = rusqlite::Connection::open(db).unwrap();
    let refuse = "CREATE TRIGGER kill BEFORE INSERT ON core_download WHEN NEW.state = 'completed' \
                  BEGIN SELECT RAISE(ABORT, 'killed'); END";
    store.execute_batch(refuse).unwrap();
    let id = engine.add(LINK).await;
    let file = engine.folder().join("a.bin");
    while !file.exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let dir = engine.end().await;
    let state = "SELECT state FROM core_download";
    let stored: String = store.query_row(state, [], |row| row.get(0)).unwrap();
    assert_eq!(stored, "running");
    store.execute_batch("DROP TRIGGER kill").unwrap();
    (dir, id)
}

#[tokio::test]
async fn an_end_waits_for_the_state_that_is_being_stored() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    let db = engine.dir.path().join("home").join("engine.db");
    let store = rusqlite::Connection::open(db).unwrap();
    // The save of `completed` is slow: this counts to 4 million before it stores.
    let slow = "CREATE TRIGGER slow BEFORE INSERT ON core_download WHEN NEW.state = 'completed' \
                BEGIN SELECT count(*) FROM (WITH RECURSIVE n(x) AS \
                (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 4000000) SELECT x FROM n); END";
    store.execute_batch(slow).unwrap();
    engine.add(LINK).await;
    let file = engine.folder().join("a.bin");
    while !file.exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The file is renamed, and the save of the state that follows it has begun or is about to.
    engine.end().await;
    let state = "SELECT state FROM core_download";
    let stored: String = store.query_row(state, [], |row| row.get(0)).unwrap();
    assert_eq!(stored, "completed");
}

#[tokio::test]
async fn a_kill_after_the_rename_is_finished_by_the_restart() {
    let script = Script::new(Plan::file(1000));
    let (dir, id) = ended_before_the_state_was_stored(&script).await;
    // The server is gone: nothing has to be asked of it.
    script.change(|plan| plan.probe_error = Some("source.missing"));
    let second = Engine::start_in(dir, &script, Setup::Normal).await;
    let item = second.until(&id, "completed").await;
    assert_eq!(item["done"].as_u64(), Some(1000));
    assert!(item["failure"].is_null(), "{item}");
    assert_eq!(second.saved("a.bin"), content(1000));
    assert_eq!(script.ranges().len(), 1);
    second.end().await;
}

#[tokio::test]
async fn a_final_file_of_another_size_stays_a_conflict_after_a_restart() {
    let script = Script::new(Plan::file(1000));
    let (dir, id) = ended_before_the_state_was_stored(&script).await;
    std::fs::write(dir.path().join("downloads").join("a.bin"), b"mine").unwrap();
    let second = Engine::start_in(dir, &script, Setup::Normal).await;
    let failed = second.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "file.exists");
    assert_eq!(second.saved("a.bin"), b"mine");
    second.end().await;
}

#[tokio::test]
async fn an_answer_that_ends_early_is_interrupted() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((200, Ending::Short)));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    let failed = engine.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "source.interrupted");
    engine.end().await;
}

#[tokio::test]
async fn a_server_that_ignores_the_range_is_not_believed() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((200, Ending::Cut)));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.until(&id, "failed").await;
    script.change(|plan| {
        plan.after = None;
        plan.from_start = true;
    });
    engine.wish(&id, "running").await;
    let failed = engine.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "source.no_ranges");
    engine.end().await;
}

#[tokio::test]
async fn a_server_that_asks_to_wait_is_busy() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.open_error = Some(SourceKind::Busy));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    let failed = engine.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "source.busy");
    assert_eq!(failed["failure"]["values"]["retry_after"], "7");
    engine.end().await;
}

#[tokio::test]
async fn what_the_source_cannot_tell_fails_the_download_with_a_code() {
    let cases: [(&str, Edit); 3] = [
        ("source.missing", |p| p.probe_error = Some("source.missing")),
        ("source.missing", |p| p.no_items = true),
        ("source.size_unknown", |p| p.size = None),
    ];
    for (code, edit) in cases {
        let script = Script::new(Plan::file(1000));
        script.change(edit);
        let engine = Engine::start(&script).await;
        let id = engine.add(LINK).await;
        let failed = engine.until(&id, "failed").await;
        assert_eq!(failed["failure"]["code"], code);
        engine.end().await;
    }
}

#[tokio::test]
async fn another_version_of_the_file_stops_the_resume_and_keeps_the_data() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((200, Ending::Cut)));
    let engine = Engine::start(&script).await;
    let id = engine.add(LINK).await;
    engine.until(&id, "failed").await;
    script.change(|plan| {
        plan.after = None;
        plan.etag = Some("\"v2\"");
    });
    engine.wish(&id, "running").await;
    let failed = engine.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "source.changed");
    assert!(engine.folder().join("a.bin.dang-tai").exists());
    engine.end().await;
}

#[tokio::test]
async fn an_unfinished_file_that_is_gone_is_loaded_again_from_the_start() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((300, Ending::Hang)));
    let (engine, id) = Engine::paused_at(&script, 300).await;
    std::fs::remove_file(engine.folder().join("a.bin.dang-tai")).unwrap();
    script.change(|plan| plan.after = None);
    engine.wish(&id, "running").await;
    engine.until(&id, "completed").await;
    assert_eq!(script.ranges(), [0..1000, 0..1000]);
    assert_eq!(engine.saved("a.bin"), content(1000));
    engine.end().await;
}

#[tokio::test]
async fn a_server_without_parts_is_loaded_again_from_the_start() {
    let script = Script::new(Plan::file(1000));
    script.change(|plan| plan.after = Some((300, Ending::Hang)));
    let (engine, id) = Engine::paused_at(&script, 300).await;
    script.change(|plan| {
        plan.after = None;
        plan.resumable = false;
    });
    engine.wish(&id, "running").await;
    engine.until(&id, "completed").await;
    assert_eq!(script.ranges().last(), Some(&(0..1000)));
    assert_eq!(engine.saved("a.bin"), content(1000));
    engine.end().await;
}

#[tokio::test]
async fn a_file_that_exists_is_not_replaced() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    std::fs::write(engine.folder().join("a.bin"), b"mine").unwrap();
    let id = engine.add(LINK).await;
    let failed = engine.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "file.exists");
    assert_eq!(engine.saved("a.bin"), b"mine");
    engine.end().await;
}

#[tokio::test]
async fn a_link_that_no_source_loads_fails_with_its_code() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;
    for (link, code) in [
        ("other://host/a", "source.unsupported"),
        ("own://host/a", "source.unsupported"),
    ] {
        let id = engine.add(link).await;
        let failed = engine.until(&id, "failed").await;
        assert_eq!(failed["failure"]["code"], code, "{link}");
    }
    engine.end().await;
}

#[tokio::test]
async fn two_sources_that_fit_equally_are_not_guessed() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::with(&script, Setup::Twins).await;
    let id = engine.add(LINK).await;
    let failed = engine.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "source.ambiguous");
    engine.end().await;
}

#[tokio::test]
async fn without_a_lane_nothing_is_loaded() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::with(&script, Setup::NoLane).await;
    let id = engine.add(LINK).await;
    let failed = engine.until(&id, "failed").await;
    assert_eq!(failed["failure"]["code"], "lane.none");
    assert_eq!(script.sent.load(Ordering::SeqCst), 0);
    engine.end().await;
}

#[tokio::test]
async fn commands_for_a_download_that_is_not_there_or_without_its_revision_are_refused() {
    let script = Script::new(Plan::file(10));
    let engine = Engine::start(&script).await;
    assert_eq!(engine.wish("dl_missing", "running").await.0, 404);
    let id = engine.add(LINK).await;
    engine.until(&id, "completed").await;
    let path = format!("/downloads/{id}");
    let body = json!({"plan": {"connections": 2}});
    let (stale, _) = engine.call("PATCH", &path, Some(&body)).await;
    assert_eq!(stale, 428);
    engine.end().await;
}
