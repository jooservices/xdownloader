//! Files that were deleted outside the app are shown as gone; old entries leave the list.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;
use tokio::sync::watch;
use xd_core::control::{Desired, Event, Plan, Snapshot, State, Target};
use xd_core::source::Request;
use xd_feature_library::{Presence, TIDY_EVERY, Tidy, TidyRecord, expired, presence, presence_of};
use xd_platform_files::DiskFiles;
use xd_store_kit::{Pool, StoredEvent};

const DAY: i64 = 86_400_000;

fn record(id: &str, finished_at: i64) -> TidyRecord {
    TidyRecord {
        id: id.to_owned(),
        path: PathBuf::from("a.bin"),
        root: "downloads".to_owned(),
        size: 4,
        finished_at,
        sha256: None,
    }
}

#[test]
fn presence_follows_the_disk_first_and_the_file_second() {
    let there = record("a", 0);
    assert_eq!(presence(&there, true, true), Presence::Here);
    assert_eq!(presence(&there, true, false), Presence::Gone);
    assert_eq!(presence(&there, false, false), Presence::DiskAway);
    assert_eq!(presence(&there, false, true), Presence::DiskAway);
}

#[test]
fn presence_has_a_word_for_the_api_and_reads_it_back() {
    for (value, word) in [
        (Presence::Here, "here"),
        (Presence::Gone, "gone"),
        (Presence::DiskAway, "disk_away"),
    ] {
        assert_eq!(value.as_str(), word);
        assert_eq!(Presence::parse(word), value);
    }
    assert_eq!(Presence::parse("something else"), Presence::Here);
}

#[test]
fn only_entries_older_than_the_days_expire() {
    let now = 100 * DAY;
    let all = [
        record("old", now - 31 * DAY),
        record("edge", now - 30 * DAY),
        record("new", now - DAY),
    ];
    assert_eq!(expired(&all, 30, now), ["old"]);
    assert_eq!(expired(&all, 1, now), ["old", "edge"]);
}

#[test]
fn zero_days_means_never() {
    assert!(expired(&[record("old", 0)], 0, 1_000 * DAY).is_empty());
}

#[test]
fn a_finish_in_the_future_does_not_expire_and_does_not_overflow() {
    assert!(expired(&[record("odd", i64::MAX)], 1, i64::MIN).is_empty());
}

struct Rig {
    _dir: tempfile::TempDir,
    folder: PathBuf,
    pool: Pool,
    tidy: Tidy,
    settings: watch::Sender<serde_json::Value>,
}

async fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("disk");
    fs::create_dir_all(&folder).unwrap();
    let pool = xd_store_kit::open(&dir.path().join("engine.db"))
        .await
        .unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    xd_feature_library::prepare(&pool).await.unwrap();
    let files = Arc::new(DiskFiles::new(BTreeMap::from([(
        "downloads".to_owned(),
        folder.clone(),
    )])));
    let (settings, watching) = watch::channel(json!({}));
    let tidy = Tidy::new(pool.clone(), files, watching);
    Rig {
        _dir: dir,
        folder,
        pool,
        tidy,
        settings,
    }
}

fn download(id: &str, name: &str, root: &str) -> Snapshot {
    Snapshot {
        id: id.to_owned(),
        name: name.to_owned(),
        target: Target {
            root: root.to_owned(),
            folder: "sub".to_owned(),
            name: None,
        },
        request: Request::default(),
        desired: Desired::Running,
        state: State::Completed,
        hold: None,
        paused_by: None,
        done: 4,
        size: Some(4),
        owner: "local".to_owned(),
        by: "user".to_owned(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: 1,
        revision: 7,
    }
}

fn put(rig: &Rig, name: &str) -> PathBuf {
    let path = rig.folder.join("sub").join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, b"data").unwrap();
    path
}

async fn changed_events(pool: &Pool) -> Vec<StoredEvent> {
    xd_store_kit::stored_events(pool).await.unwrap()
}

#[tokio::test]
async fn ac1_a_file_deleted_in_the_file_manager_is_gone() {
    let rig = rig().await;
    let path = put(&rig, "a.bin");
    let items = [download("dl_1", "a.bin", "downloads")];
    rig.tidy.check(&items, 10).await.unwrap();
    assert_eq!(
        presence_of(&rig.pool, "dl_1").await.unwrap().0,
        Presence::Here
    );

    fs::remove_file(&path).unwrap();
    rig.tidy.check(&items, 20).await.unwrap();
    assert_eq!(
        presence_of(&rig.pool, "dl_1").await.unwrap().0,
        Presence::Gone
    );
    assert!(path.parent().unwrap().is_dir(), "the folder is left alone");

    fs::write(&path, b"back").unwrap();
    rig.tidy.check(&items, 30).await.unwrap();
    assert_eq!(
        presence_of(&rig.pool, "dl_1").await.unwrap().0,
        Presence::Here
    );
}

#[tokio::test]
async fn ac2_a_disk_that_is_not_connected_is_away_and_never_gone() {
    let rig = rig().await;
    put(&rig, "a.bin");
    let items = [download("dl_1", "a.bin", "downloads")];
    rig.tidy.check(&items, 10).await.unwrap();

    fs::remove_dir_all(&rig.folder).unwrap();
    rig.tidy.check(&items, 20).await.unwrap();
    assert_eq!(
        presence_of(&rig.pool, "dl_1").await.unwrap().0,
        Presence::DiskAway
    );

    fs::create_dir_all(&rig.folder).unwrap();
    rig.tidy.check(&items, 30).await.unwrap();
    assert_eq!(
        presence_of(&rig.pool, "dl_1").await.unwrap().0,
        Presence::Gone
    );
}

#[tokio::test]
async fn a_folder_the_engine_does_not_know_is_a_disk_that_is_away() {
    let rig = rig().await;
    let items = [download("dl_1", "a.bin", "usb")];
    rig.tidy.check(&items, 10).await.unwrap();
    assert_eq!(
        presence_of(&rig.pool, "dl_1").await.unwrap().0,
        Presence::DiskAway
    );
}

#[tokio::test]
async fn a_change_tells_changed_once_and_a_repeat_tells_nothing() {
    let rig = rig().await;
    let path = put(&rig, "a.bin");
    let items = [download("dl_1", "a.bin", "downloads")];
    rig.tidy.check(&items, 10).await.unwrap();
    assert!(
        changed_events(&rig.pool).await.is_empty(),
        "here is the start value"
    );

    fs::remove_file(&path).unwrap();
    rig.tidy.check(&items, 20).await.unwrap();
    rig.tidy.check(&items, 30).await.unwrap();
    let events = changed_events(&rig.pool).await;
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].event,
        Event::Changed {
            id: "dl_1".to_owned(),
            revision: 7
        }
    );
}

#[tokio::test]
async fn the_finish_time_is_the_first_check_and_never_moves() {
    let rig = rig().await;
    put(&rig, "a.bin");
    let items = [download("dl_1", "a.bin", "downloads")];
    let first = rig.tidy.check(&items, 10).await.unwrap();
    let second = rig.tidy.check(&items, 99).await.unwrap();
    assert_eq!(first[0].finished_at, 10);
    assert_eq!(second[0].finished_at, 10);
    assert_eq!(presence_of(&rig.pool, "dl_1").await.unwrap().1, Some(10));
    assert_eq!(
        presence_of(&rig.pool, "dl_x").await.unwrap(),
        (Presence::Here, None)
    );
}

#[tokio::test]
async fn the_records_carry_the_path_and_the_size() {
    let rig = rig().await;
    let path = put(&rig, "a.bin");
    let records = rig
        .tidy
        .check(&[download("dl_1", "a.bin", "downloads")], 10)
        .await
        .unwrap();
    assert_eq!(records[0].path, path);
    assert_eq!(
        (records[0].size, records[0].root.as_str()),
        (4, "downloads")
    );
}

#[tokio::test]
async fn the_check_runs_at_most_every_five_minutes() {
    let rig = rig().await;
    assert_eq!(TIDY_EVERY, 300_000);
    assert!(rig.tidy.due(1_000));
    assert!(!rig.tidy.due(1_000 + TIDY_EVERY - 1));
    assert!(rig.tidy.due(1_000 + TIDY_EVERY));
}

#[tokio::test]
async fn the_days_come_from_the_setting_and_a_wrong_value_means_never() {
    let rig = rig().await;
    assert_eq!(rig.tidy.days(), 0);
    rig.settings
        .send(json!({ "remove_after_days": 30 }))
        .unwrap();
    assert_eq!(rig.tidy.days(), 30);
    rig.settings
        .send(json!({ "remove_after_days": 70000 }))
        .unwrap();
    assert_eq!(rig.tidy.days(), 0);
    rig.settings
        .send(json!({ "remove_after_days": "x" }))
        .unwrap();
    assert_eq!(rig.tidy.days(), 0);
}

#[tokio::test]
async fn check_with_uses_recorded_completion_time_and_falls_back_to_library_presence() {
    use std::collections::HashMap;

    let rig = rig().await;
    put(&rig, "recorded.bin");
    put(&rig, "legacy.bin");
    put(&rig, "unseen.bin");
    let recorded = download("dl_recorded", "recorded.bin", "downloads");
    let legacy = download("dl_legacy", "legacy.bin", "downloads");
    let unseen = download("dl_unseen", "unseen.bin", "downloads");

    // Seed legacy and stale library_presence rows to mimic pre-change records.
    rig.tidy
        .check(&[recorded.clone(), legacy.clone()], 500)
        .await
        .unwrap();
    assert_eq!(
        presence_of(&rig.pool, "dl_recorded").await.unwrap().1,
        Some(500)
    );
    assert_eq!(
        presence_of(&rig.pool, "dl_legacy").await.unwrap().1,
        Some(500)
    );

    let times = HashMap::from([("dl_recorded".to_owned(), 100)]);
    let items = [recorded, legacy, unseen];
    let records = rig.tidy.check_with(&items, &times, 900).await.unwrap();
    assert_eq!(records[0].finished_at, 100, "recorded completion time wins");
    assert_eq!(
        records[1].finished_at, 500,
        "legacy row keeps library_presence fallback"
    );
    assert_eq!(
        records[2].finished_at, 900,
        "unseen legacy download falls back to first check time"
    );
    assert_eq!(
        presence_of(&rig.pool, "dl_recorded").await.unwrap().1,
        Some(100)
    );
    assert_eq!(
        presence_of(&rig.pool, "dl_legacy").await.unwrap().1,
        Some(500)
    );
    assert_eq!(
        presence_of(&rig.pool, "dl_unseen").await.unwrap().1,
        Some(900)
    );
}
