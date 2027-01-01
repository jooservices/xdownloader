//! The check of the finished files, run on the downloads of the fake core.
use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;
use tokio::sync::watch;
use xd_core::control::State;
use xd_feature_library::Tidy;
use xd_platform_files::DiskFiles;

use super::common::{Parts, Rig, rig, rig_with};

const DOWNLOADS: &str = "/api/v1/downloads";

const DAY: i64 = 86_400_000;

/// A completed download whose file is on the disk, or was there.
fn completed(rig: &Rig, name: &str, on_disk: bool) -> String {
    let id = rig.fake.seed(&format!("/{name}"), 1);
    {
        let mut all = rig.fake.all.lock().unwrap();
        let item = all.iter_mut().find(|s| s.id == id).unwrap();
        item.state = State::Completed;
        item.target.root = "downloads".into();
    }
    if on_disk {
        std::fs::write(rig.folder.join(name), b"data").unwrap();
    }
    id
}

async fn tidy_of(rig: &Rig, days: u32) -> Tidy {
    xd_feature_library::prepare(&rig.state.pool).await.unwrap();
    let files = Arc::new(DiskFiles::new(BTreeMap::from([(
        "downloads".to_owned(),
        rig.folder.clone(),
    )])));
    let (_keep, settings) = watch::channel(json!({ "remove_after_days": days }));
    // The sender may go: the receiver keeps the last value.
    Tidy::new(rig.state.pool.clone(), files, settings)
}

async fn presence_of(rig: &Rig, id: &str) -> String {
    let answer = rig.get(&format!("/api/v1/downloads/{id}")).await;
    answer.body["presence"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn ac1_a_file_deleted_outside_the_app_is_gone_in_the_list() {
    let rig = rig().await;
    let kept = completed(&rig, "kept.bin", true);
    let lost = completed(&rig, "a.bin", false);
    let tidy = tidy_of(&rig, 0).await;
    let left = xd_runtime::tidy::run(&tidy, rig.fake.as_ref(), &rig.store, 1_700_000_000_000)
        .await
        .unwrap();
    assert_eq!(left, 0);
    assert_eq!(presence_of(&rig, &lost).await, "gone");
    assert_eq!(presence_of(&rig, &kept).await, "here");
}

#[tokio::test]
async fn ac2_an_unplugged_disk_is_away_and_not_gone() {
    let rig = rig().await;
    let lost = completed(&rig, "a.bin", false);
    let tidy = tidy_of(&rig, 0).await;
    std::fs::remove_dir_all(&rig.folder).unwrap();
    xd_runtime::tidy::run(&tidy, rig.fake.as_ref(), &rig.store, 1)
        .await
        .unwrap();
    assert_eq!(presence_of(&rig, &lost).await, "disk_away");
}

#[tokio::test]
async fn old_entries_leave_the_list_and_their_files_stay() {
    let rig = rig().await;
    let old = completed(&rig, "old.bin", true);
    let young = completed(&rig, "young.bin", true);
    let tidy = tidy_of(&rig, 30).await;
    let start = 1_700_000_000_000;
    xd_runtime::tidy::run(&tidy, rig.fake.as_ref(), &rig.store, start)
        .await
        .unwrap();
    assert!(rig.fake.removed.lock().unwrap().is_empty());

    // The first check is the time both were seen; 31 days later only a newer one stays.
    rig.state
        .pool
        .write(move |tx| {
            tx.execute(
                "UPDATE library_presence SET finished_at = ?1 WHERE download_id = ?2",
                rusqlite::params![start + 30 * DAY, young],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let left = xd_runtime::tidy::run(&tidy, rig.fake.as_ref(), &rig.store, start + 31 * DAY)
        .await
        .unwrap();
    assert_eq!(left, 1);
    assert_eq!(*rig.fake.removed.lock().unwrap(), [(old, None)]);
    assert!(rig.folder.join("old.bin").is_file(), "the file stays");
}

async fn wait_for(rig: &Rig, id: &str, wanted: &str) {
    for _ in 0..200 {
        if presence_of(rig, id).await == wanted {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{id} never became {wanted}");
}

#[tokio::test]
async fn reading_the_list_starts_the_check_and_the_next_one_waits_five_minutes() {
    let rig = rig_with(Parts {
        tidy: true,
        ..Parts::default()
    })
    .await;
    let first = completed(&rig, "a.bin", false);
    assert_eq!(presence_of(&rig, &first).await, "here");
    rig.get(DOWNLOADS).await;
    wait_for(&rig, &first, "gone").await;

    let second = completed(&rig, "b.bin", false);
    rig.get(DOWNLOADS).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(presence_of(&rig, &second).await, "here", "not yet due");
}
