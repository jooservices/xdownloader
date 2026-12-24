use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use xd_core::control::{Event, Page, Query, Snapshot};
use xd_core::resume::Mark;
use xd_test_kit::store_suite::StoreError;
use xd_test_kit::{DownloadStore, store_suite};

#[derive(Clone, Copy, PartialEq)]
enum Flaw {
    None,
    LosesEvent,
    LosesRemoveEvent,
    LosesMark,
    KeepsOld,
    EventsBackwards,
    OldestFirst,
    KeepsRemoved,
    ForgetsOnReopen,
    FailsToSave,
    FailsToLoad,
    FailsToList,
    FailsToRemove,
    FailsToReadEvents,
    InventsEvents,
}

#[derive(Default)]
struct Data {
    items: Vec<(Snapshot, Option<Mark>)>,
    events: Vec<Event>,
}

struct Memory {
    flaw: Flaw,
    data: Arc<Mutex<Data>>,
}

fn broken() -> StoreError {
    StoreError::Sql("broken".into())
}

#[async_trait]
impl DownloadStore for Memory {
    async fn save(
        &self,
        s: &Snapshot,
        mark: Option<&Mark>,
        event: Option<&Event>,
    ) -> Result<(), StoreError> {
        if self.flaw == Flaw::FailsToSave {
            return Err(broken());
        }
        let mut data = self.data.lock().expect("lock");
        let old = data.items.iter().position(|(x, _)| x.id == s.id);
        let entry = (
            s.clone(),
            mark.filter(|_| self.flaw != Flaw::LosesMark).cloned(),
        );
        match old {
            Some(_) if self.flaw == Flaw::KeepsOld => data.items.push(entry),
            Some(at) => data.items[at] = entry,
            None => data.items.push(entry),
        }
        let first = data.events.is_empty();
        let lost = self.flaw == Flaw::LosesEvent || (self.flaw == Flaw::EventsBackwards && !first);
        match event {
            Some(e) if self.flaw == Flaw::EventsBackwards && !first => {
                data.events.insert(0, e.clone())
            }
            Some(e) if !lost => data.events.push(e.clone()),
            _ => {}
        }
        if self.flaw == Flaw::InventsEvents && event.is_none() {
            data.events.push(Event::Removed { id: "x".into() });
        }
        Ok(())
    }

    async fn load(&self) -> Result<Vec<(Snapshot, Option<Mark>)>, StoreError> {
        if self.flaw == Flaw::FailsToLoad {
            return Err(broken());
        }
        Ok(self.data.lock().expect("lock").items.clone())
    }

    async fn list(&self, _query: &Query) -> Result<Page, StoreError> {
        if self.flaw == Flaw::FailsToList {
            return Err(broken());
        }
        let mut items: Vec<Snapshot> = self
            .data
            .lock()
            .expect("lock")
            .items
            .iter()
            .map(|(s, _)| s.clone())
            .collect();
        items.sort_by_key(|s| (s.added_at, s.id.clone()));
        if self.flaw != Flaw::OldestFirst {
            items.reverse();
        }
        Ok(Page { items, next: None })
    }

    async fn remove(&self, id: &str, event: &Event) -> Result<(), StoreError> {
        if self.flaw == Flaw::FailsToRemove {
            return Err(broken());
        }
        let mut data = self.data.lock().expect("lock");
        if self.flaw != Flaw::KeepsRemoved {
            data.items.retain(|(s, _)| s.id != id);
        }
        if self.flaw != Flaw::LosesRemoveEvent {
            data.events.push(event.clone());
        }
        Ok(())
    }

    async fn events(&self) -> Result<Vec<Event>, StoreError> {
        if self.flaw == Flaw::FailsToReadEvents {
            return Err(broken());
        }
        Ok(self.data.lock().expect("lock").events.clone())
    }
}

async fn run(flaw: Flaw) {
    let data = Arc::new(Mutex::new(Data::default()));
    let opened = Mutex::new(0_u32);
    store_suite(async || {
        let mut count = opened.lock().expect("lock");
        *count += 1;
        let again = *count > 1;
        let fresh = again && flaw == Flaw::ForgetsOnReopen;
        let shared = if fresh {
            Arc::new(Mutex::new(Data::default()))
        } else {
            Arc::clone(&data)
        };
        Arc::new(Memory { flaw, data: shared }) as Arc<dyn DownloadStore>
    })
    .await;
}

#[tokio::test]
async fn test_correct_store_passes_ac3() {
    run(Flaw::None).await;
}

#[tokio::test]
#[should_panic(expected = "event_with_change")]
async fn test_store_that_loses_the_event_fails_ac2() {
    run(Flaw::LosesEvent).await;
}

#[tokio::test]
#[should_panic(expected = "event_with_remove")]
async fn test_store_that_loses_the_removal_event_fails() {
    run(Flaw::LosesRemoveEvent).await;
}

#[tokio::test]
#[should_panic(expected = "change_stored")]
async fn test_store_that_loses_the_mark_fails() {
    run(Flaw::LosesMark).await;
}

#[tokio::test]
#[should_panic(expected = "same_id_replaces")]
async fn test_store_that_keeps_the_old_entry_fails() {
    run(Flaw::KeepsOld).await;
}

#[tokio::test]
#[should_panic(expected = "event_order")]
async fn test_store_with_events_in_the_wrong_order_fails() {
    run(Flaw::EventsBackwards).await;
}

#[tokio::test]
#[should_panic(expected = "list_newest_first")]
async fn test_store_that_lists_oldest_first_fails() {
    run(Flaw::OldestFirst).await;
}

#[tokio::test]
#[should_panic(expected = "remove: the download is still there")]
async fn test_store_that_keeps_a_removed_download_fails() {
    run(Flaw::KeepsRemoved).await;
}

#[tokio::test]
#[should_panic(expected = "reopen")]
async fn test_store_that_forgets_on_reopen_fails() {
    run(Flaw::ForgetsOnReopen).await;
}

#[tokio::test]
#[should_panic(expected = "no_event_without_event")]
async fn test_store_that_invents_events_fails() {
    run(Flaw::InventsEvents).await;
}

#[tokio::test]
#[should_panic(expected = "store_failed")]
async fn test_failing_save_is_reported() {
    run(Flaw::FailsToSave).await;
}

#[tokio::test]
#[should_panic(expected = "store_failed")]
async fn test_failing_load_is_reported() {
    run(Flaw::FailsToLoad).await;
}

#[tokio::test]
#[should_panic(expected = "store_failed")]
async fn test_failing_list_is_reported() {
    run(Flaw::FailsToList).await;
}

#[tokio::test]
#[should_panic(expected = "store_failed")]
async fn test_failing_remove_is_reported() {
    run(Flaw::FailsToRemove).await;
}

#[tokio::test]
#[should_panic(expected = "store_failed")]
async fn test_failing_event_read_is_reported() {
    run(Flaw::FailsToReadEvents).await;
}
