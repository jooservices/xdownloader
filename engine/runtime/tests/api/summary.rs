//! `GET /summary`: the counts by state and the speed of the downloads that run.
use async_trait::async_trait;
use xd_api_kit::{Progress, ProgressHub};
use xd_core::control::{Event, Page, Query, Snapshot, State};
use xd_core::resume::Mark;
use xd_runtime::http::{summary, try_summary};
use xd_test_kit::store_suite::{DownloadStore, StoreError};

use crate::common::{Rig, rig, snapshot};

async fn seed(rig: &Rig, first: u32, state: State, count: u32) {
    for number in first..first + count {
        rig.store
            .put(&snapshot(number, state), None, None)
            .await
            .expect("saved");
    }
}

fn moving(id: &str, bytes_per_sec: u64) -> Progress {
    Progress {
        id: id.to_owned(),
        done: 1,
        size: None,
        bytes_per_sec,
        left_seconds: None,
    }
}

#[tokio::test]
async fn ac1_every_count_and_the_total_speed_are_right() {
    let rig = rig().await;
    seed(&rig, 1, State::Running, 2).await;
    seed(&rig, 10, State::Queued, 1).await;
    seed(&rig, 20, State::Held, 1).await;
    seed(&rig, 30, State::Failed, 1).await;
    seed(&rig, 40, State::Completed, 3).await;
    let answer = rig.get("/api/v1/summary").await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    assert_eq!(
        answer.body,
        serde_json::json!({
            "bytes_per_sec": 0,
            "counts": {
                "all": 8, "running": 2, "queued": 1, "paused": 0, "completed": 3, "attention": 2
            }
        })
    );
}

#[tokio::test]
async fn a_paused_download_is_counted_and_is_no_attention() {
    let rig = rig().await;
    seed(&rig, 1, State::Paused, 2).await;
    let counts = &rig.get("/api/v1/summary").await.body["counts"];
    assert_eq!(counts["paused"], 2);
    assert_eq!(counts["all"], 2);
    assert_eq!(counts["attention"], 0);
}

#[tokio::test]
async fn the_speed_is_the_sum_of_the_downloads_that_run_and_stays_after_the_feed_took_it() {
    let rig = rig().await;
    seed(&rig, 1, State::Running, 2).await;
    seed(&rig, 10, State::Completed, 1).await;
    rig.hub.put(moving(&snapshot(1, State::Running).id, 100));
    rig.hub.put(moving(&snapshot(2, State::Running).id, 250));
    // A download that is done reported a speed once; it does not count any more.
    rig.hub.put(moving(&snapshot(10, State::Completed).id, 999));
    let first = rig.get("/api/v1/summary").await;
    assert_eq!(first.body["bytes_per_sec"], 350);
    let _ = rig.hub.take_changed();
    let again = rig.get("/api/v1/summary").await;
    assert_eq!(again.body["bytes_per_sec"], 350);
}

#[tokio::test]
async fn more_downloads_than_one_page_are_all_counted() {
    let rig = rig().await;
    seed(&rig, 1, State::Queued, 501).await;
    let counts = &rig.get("/api/v1/summary").await.body["counts"];
    assert_eq!(counts["queued"], 501);
    assert_eq!(counts["all"], 501);
}

#[tokio::test]
async fn only_the_downloads_of_the_user_are_counted() {
    let rig = rig().await;
    seed(&rig, 1, State::Queued, 1).await;
    let mut other = snapshot(2, State::Queued);
    other.owner = "someone".into();
    rig.store.put(&other, None, None).await.expect("saved");
    let hub = ProgressHub::new();
    let store = &*rig.store;
    assert_eq!(summary(store, &hub, Some("local")).await.counts.all, 1);
    assert_eq!(summary(store, &hub, Some("someone")).await.counts.all, 1);
    assert_eq!(summary(store, &hub, None).await.counts.all, 2);
}

/// A store that cannot be read.
struct Broken(StoreError);

#[async_trait]
impl DownloadStore for Broken {
    async fn save(
        &self,
        _: &Snapshot,
        _: Option<&Mark>,
        _: Option<&Event>,
    ) -> Result<(), StoreError> {
        Err(self.0.clone())
    }
    async fn load(&self) -> Result<Vec<(Snapshot, Option<Mark>)>, StoreError> {
        Err(self.0.clone())
    }
    async fn list(&self, _: &Query) -> Result<Page, StoreError> {
        Err(self.0.clone())
    }
    async fn remove(&self, _: &str, _: &Event) -> Result<(), StoreError> {
        Err(self.0.clone())
    }
    async fn events(&self) -> Result<Vec<Event>, StoreError> {
        Err(self.0.clone())
    }
}

#[tokio::test]
async fn a_store_that_fails_is_an_error_for_the_route_and_empty_for_the_plain_function() {
    let hub = ProgressHub::new();
    let broken = Broken(StoreError::Busy);
    assert_eq!(
        try_summary(&broken, &hub, None).await,
        Err(StoreError::Busy)
    );
    let empty = summary(&broken, &hub, None).await;
    assert_eq!((empty.bytes_per_sec, empty.counts.all), (0, 0));
    // The store of the tests answers every call of the other methods too.
    assert!(
        broken
            .save(&snapshot(1, State::Queued), None, None)
            .await
            .is_err()
    );
    assert!(broken.load().await.is_err());
    assert!(
        broken
            .remove("x", &Event::Removed { id: "x".into() })
            .await
            .is_err()
    );
    assert!(broken.events().await.is_err());
}
