//! Which queued downloads start: the limits of the queues and of their sites decide.
//!
//! The supervisor starts nothing by itself. This task asks the admission rules of the core after
//! every event (a download is added or ends, a queue changes) and gives a turn to each download
//! they name. The waiting ones are put in order first: priority, then the place the user gave.
use std::sync::Arc;

use tokio::sync::broadcast;
use xd_core::admission;
use xd_core::control::{Event, Events, Stop};
use xd_core::supervisor::Supervisor;
use xd_core::transition::Signal;

use crate::store::SqliteDownloads;

/// The task that starts the downloads whose turn has come.
pub(crate) struct Scheduler {
    store: Arc<SqliteDownloads>,
    supervisor: Arc<Supervisor>,
    events: broadcast::Receiver<Event>,
}

impl Scheduler {
    /// A scheduler that hears every event from now on.
    pub(crate) fn new(
        store: Arc<SqliteDownloads>,
        supervisor: Arc<Supervisor>,
        events: &Events,
    ) -> Self {
        Self {
            store,
            supervisor,
            events: events.0.subscribe(),
        }
    }

    /// Gives a turn to the downloads that may start now. Each turn is finished before the next
    /// one, so the count of running downloads is right when the rules are asked again.
    pub(crate) async fn fill(&self) {
        let mut turns = self.store.turns().await.unwrap_or_default();
        admission::order(&mut turns.waiting, &turns.places);
        let ids = admission::start_unless_paused(
            &turns.waiting,
            &turns.running,
            &turns.limits,
            &turns.paused_queues,
        );
        for id in ids {
            self.supervisor.signal(&id, 0, Signal::Turn).await;
        }
    }

    /// Fills now and after every event, until `stop`. The supervisor holds a sender of the events,
    /// so the channel is never closed while this task lives; a missed event only means a fill.
    pub(crate) async fn run(mut self, mut stop: Stop) {
        loop {
            self.fill().await;
            tokio::select! {
                () = stop.wait() => return,
                _ = self.events.recv() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::Duration;

    use tokio::sync::{RwLock, broadcast, watch};
    use xd_core::module::Registry;
    use xd_platform_files::DiskFiles;

    use super::*;

    async fn scheduler(dir: &std::path::Path, events: &Events) -> Scheduler {
        let pool = xd_store_kit::open(&dir.join("engine.db")).await.unwrap();
        let store = Arc::new(SqliteDownloads::open(pool).await.unwrap());
        let files = Arc::new(DiskFiles::new(BTreeMap::new()));
        let registry = Arc::new(RwLock::new(Registry::default()));
        let hub = Arc::new(xd_api_kit::ProgressHub::new());
        let work = Arc::new(crate::transfer::Transfer::new(registry, files, hub));
        let supervisor = Arc::new(Supervisor::by_caller(store.clone(), work, events.clone()));
        Scheduler::new(store, supervisor, events)
    }

    #[tokio::test]
    async fn the_task_goes_on_after_it_missed_events_and_ends_on_the_stop() {
        let dir = tempfile::tempdir().unwrap();
        let events = Events(broadcast::channel(1).0);
        let scheduler = scheduler(dir.path(), &events).await;
        for n in 0..3 {
            let id = n.to_string();
            let _ = events.0.send(Event::Removed { id });
        }
        let (stop, rx) = watch::channel(false);
        let task = tokio::spawn(scheduler.run(Stop(rx)));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!task.is_finished());
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("the task ends")
            .unwrap();
    }
}
