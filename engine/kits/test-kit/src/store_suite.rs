//! The shared suite every store of downloads has to pass: change and event together, order, reopen.

use std::sync::Arc;

use async_trait::async_trait;
use xd_core::control::{Desired, Event, Page, Plan, Query, Snapshot, State, Target};
use xd_core::resume::{Mark, SavedPiece};
use xd_core::source::Request;

/// What can go wrong with a store. The codes are `disk.full`, `store.busy`, `store.damaged`,
/// `store.newer` and `store.failed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The disk is full.
    Full,
    /// Another writer holds the file for too long.
    Busy,
    /// The file is not usable.
    Damaged(String),
    /// The file was written by a newer version.
    Newer {
        /// Version in the file.
        found: u32,
        /// Newest version this program knows.
        supported: u32,
    },
    /// Any other failure.
    Sql(String),
}

/// The store of downloads: a change and its event are written together.
#[async_trait]
pub trait DownloadStore: Send + Sync {
    /// Writes the download, its mark and the event in one step. The same id replaces the old entry.
    async fn save(
        &self,
        s: &Snapshot,
        mark: Option<&Mark>,
        event: Option<&Event>,
    ) -> Result<(), StoreError>;
    /// Every download with its mark.
    async fn load(&self) -> Result<Vec<(Snapshot, Option<Mark>)>, StoreError>;
    /// One page of the list.
    async fn list(&self, query: &Query) -> Result<Page, StoreError>;
    /// Takes the download out and writes the event in the same step.
    async fn remove(&self, id: &str, event: &Event) -> Result<(), StoreError>;
    /// Every stored event, oldest first. Added to the contract of the ticket: without it the
    /// suite cannot see whether an event was written.
    async fn events(&self) -> Result<Vec<Event>, StoreError>;
}

fn id(number: u32) -> String {
    format!("dl_{number:026}")
}

fn download(number: u32, added_at: i64) -> Snapshot {
    Snapshot {
        id: id(number),
        name: format!("file{number}.bin"),
        target: Target::default(),
        request: Request::default(),
        desired: Desired::Running,
        state: State::Queued,
        hold: None,
        paused_by: None,
        done: 0,
        size: Some(1000),
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at,
        revision: 1,
    }
}

fn mark() -> Mark {
    Mark {
        version: 1,
        validator: None,
        size: Some(1000),
        modified: Some(5),
        pieces: vec![SavedPiece {
            start: 0,
            end: 500,
            done: 100,
        }],
    }
}

fn changed(snapshot: &Snapshot) -> Event {
    Event::Changed {
        id: snapshot.id.clone(),
        revision: snapshot.revision,
    }
}

type Facts = (String, String, u64, u64, State, i64);

/// The fields that make a download the same download.
fn facts(snapshot: &Snapshot) -> Facts {
    (
        snapshot.id.clone(),
        snapshot.name.clone(),
        snapshot.revision,
        snapshot.done,
        snapshot.state,
        snapshot.added_at,
    )
}

fn ids(snapshots: &[Snapshot]) -> Vec<String> {
    snapshots.iter().map(|s| s.id.clone()).collect()
}

fn failed(error: StoreError) -> ! {
    panic!("store_failed: {error:?}")
}

async fn save(store: &dyn DownloadStore, s: &Snapshot, mark: Option<&Mark>, event: Option<&Event>) {
    store
        .save(s, mark, event)
        .await
        .unwrap_or_else(|error| failed(error));
}

async fn events(store: &dyn DownloadStore) -> Vec<Event> {
    store.events().await.unwrap_or_else(|error| failed(error))
}

async fn load(store: &dyn DownloadStore) -> Vec<(Snapshot, Option<Mark>)> {
    store.load().await.unwrap_or_else(|error| failed(error))
}

async fn listed(store: &dyn DownloadStore) -> Vec<String> {
    let page = store
        .list(&Query::default())
        .await
        .unwrap_or_else(|error| failed(error));
    ids(&page.items)
}

async fn stored(store: &dyn DownloadStore) -> Vec<(Facts, Option<Mark>)> {
    let items = load(store).await;
    items.into_iter().map(|(s, m)| (facts(&s), m)).collect()
}

async fn check_event_with_change(store: &dyn DownloadStore) {
    let first = download(1, 10);
    let event = changed(&first);
    save(store, &first, Some(&mark()), Some(&event)).await;
    assert!(
        events(store).await == [event],
        "event_with_change: the change has no event"
    );
    assert!(
        stored(store).await == [(facts(&first), Some(mark()))],
        "change_stored: the download or its mark was not kept"
    );
}

async fn check_no_event_without_one(store: &dyn DownloadStore) {
    save(store, &download(2, 20), None, None).await;
    assert!(
        events(store).await.len() == 1,
        "no_event_without_event: an event appeared from nothing"
    );
}

async fn check_replace(store: &dyn DownloadStore) {
    let mut again = download(1, 10);
    again.revision = 2;
    again.name = "renamed.bin".into();
    let event = changed(&again);
    save(store, &again, None, Some(&event)).await;
    let same: Vec<_> = stored(store)
        .await
        .into_iter()
        .filter(|(f, _)| f.0 == again.id)
        .collect();
    assert!(
        same == [(facts(&again), None)],
        "same_id_replaces: the new values were not kept in place of the old"
    );
    assert!(
        events(store).await.last() == Some(&event),
        "event_order: the newest event is not the last"
    );
}

async fn check_order(store: &dyn DownloadStore) {
    let third = download(3, 30);
    save(store, &third, None, Some(&changed(&third))).await;
    assert!(
        listed(store).await == [id(3), id(2), id(1)],
        "list_newest_first: the list is not newest first"
    );
    let wanted = [(1, 1), (1, 2), (3, 1)].map(|(number, revision)| Event::Changed {
        id: id(number),
        revision,
    });
    assert!(
        events(store).await == wanted,
        "event_order: events are not in the order they were saved"
    );
}

async fn check_remove(store: &dyn DownloadStore) {
    let gone = Event::Removed { id: id(2) };
    store
        .remove(&id(2), &gone)
        .await
        .unwrap_or_else(|error| failed(error));
    assert!(
        events(store).await.last() == Some(&gone),
        "event_with_remove: the removal has no event"
    );
    assert!(
        (listed(store).await, stored(store).await.len()) == (vec![id(3), id(1)], 2),
        "remove: the download is still there or others went with it"
    );
}

async fn kept(store: &dyn DownloadStore) -> (Vec<(String, Option<Mark>)>, Vec<Event>, Vec<String>) {
    let items = load(store).await.into_iter().map(|(s, m)| (s.id, m));
    (items.collect(), events(store).await, listed(store).await)
}

/// Runs the shared checks on one store.
///
/// `reopen` gives a store on the same data as the one before: a new connection to the same file,
/// or the same memory.
///
/// # Panics
/// With the name of the first rule the store breaks: `event_with_change`, `change_stored`,
/// `no_event_without_event`, `same_id_replaces`, `event_order`, `list_newest_first`,
/// `event_with_remove`, `remove`, `reopen` or `store_failed`.
pub async fn store_suite<F: AsyncFn() -> Arc<dyn DownloadStore>>(reopen: F) {
    let store = reopen().await;
    check_all(store.as_ref()).await;
    let again = reopen().await;
    assert!(
        kept(store.as_ref()).await == kept(again.as_ref()).await,
        "reopen: the stored data differs after reopening"
    );
}

async fn check_all(store: &dyn DownloadStore) {
    check_event_with_change(store).await;
    check_no_event_without_one(store).await;
    check_replace(store).await;
    check_order(store).await;
    check_remove(store).await;
}
