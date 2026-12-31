//! After a restart everything goes on as the user left it: the list is rebuilt from the store,
//! every resume mark is checked and the downloads are handed to the supervisor again. A file that
//! got its final name before the engine could store that is complete.
use xd_core::control::{Desired, Event, Snapshot, State};
use xd_core::files::Files;
use xd_core::resume::Mark;
use xd_core::supervisor::Supervisor;
use xd_test_kit::store_suite::{DownloadStore, StoreError};

use crate::transfer::{final_place, partial_place};

/// The state a stored download has when the engine starts again: what ran or waited waits again
/// when the user wants it to run, and is paused otherwise; the other states stay.
#[must_use]
pub fn after_restart(state: State, desired: Desired) -> State {
    match (state, desired) {
        (State::Running | State::Queued, Desired::Running) => State::Queued,
        (State::Running | State::Queued, Desired::Paused) => State::Paused,
        (other, _) => other,
    }
}

/// Whether a resume mark can be believed: the pieces are sorted, none overlaps another, each
/// piece holds its done bytes, and no piece ends behind the size when the size is known.
#[must_use]
pub fn mark_is_sane(mark: &Mark) -> bool {
    let inside = |end: u64| mark.size.is_none_or(|size| end <= size);
    let each = mark.pieces.iter().all(|piece| {
        let kept = piece.start.checked_add(piece.done);
        kept.is_some_and(|kept| kept <= piece.end) && inside(piece.end)
    });
    let apart = mark
        .pieces
        .windows(2)
        .all(|pair| pair[0].end <= pair[1].start);
    each && apart
}

/// The fact that a mark was not believed. It is stored with the change, so it is in the log of
/// events even when nobody listened.
fn damaged(id: &str) -> Event {
    Event::Module {
        name: "core.mark.damaged".to_owned(),
        version: 1,
        subject: id.to_owned(),
        data: serde_json::json!({ "code": "mark.damaged" }),
    }
}

/// The download as it goes on, the mark it goes on with, and what must be written first.
struct Step {
    snapshot: Snapshot,
    mark: Option<Mark>,
    event: Option<Event>,
    changed: bool,
}

fn step(mut snapshot: Snapshot, mark: Option<Mark>) -> Step {
    let state = after_restart(snapshot.state, snapshot.desired);
    let had_mark = mark.is_some();
    let mark = mark.filter(mark_is_sane);
    // Nothing of a mark that is not believed can be used: this download starts again from 0.
    let insane = had_mark && mark.is_none();
    let event = insane.then(|| damaged(&snapshot.id));
    let changed = insane || state != snapshot.state;
    if insane {
        snapshot.done = 0;
    }
    snapshot.state = state;
    snapshot.revision += u64::from(changed);
    Step {
        snapshot,
        mark,
        event,
        changed,
    }
}

/// The size of the file, when the stored state says it ran, the mark holds every byte, the
/// unfinished file is gone and the finished one has that size: it was published, and the engine
/// ended before it stored that. A finished file of another size is somebody else's.
async fn published(files: &dyn Files, snapshot: &Snapshot, mark: Option<&Mark>) -> Option<u64> {
    let mark = mark.filter(|mark| mark_is_sane(mark))?;
    let size = mark.size?;
    let all = mark.pieces.iter().map(|piece| piece.done).sum::<u64>() == size;
    if snapshot.state != State::Running || !all {
        return None;
    }
    let partial = files.open(&partial_place(snapshot)).await;
    if partial.err()?.code != "disk.folder_missing" {
        return None;
    }
    let file = files.open(&final_place(snapshot)).await.ok()?;
    let tail = file.read_at(size.saturating_sub(1), 2).await.ok()?;
    (tail.len() as u64 == size.min(1)).then_some(size)
}

fn completed(mut snapshot: Snapshot, mark: Option<Mark>, size: u64) -> Step {
    snapshot
        .request
        .headers
        .retain(|(name, _)| !xd_core::source::is_secret_header(name));
    snapshot.state = State::Completed;
    snapshot.done = size;
    snapshot.size = Some(size);
    snapshot.revision += 1;
    let event = Some(Event::Completed {
        id: snapshot.id.clone(),
    });
    Step {
        snapshot,
        mark,
        event,
        changed: true,
    }
}

/// Rebuilds the list from the store, decides the new state of each download, checks each mark
/// and hands each download to the supervisor, where what is queued gets its turn like every other.
/// A change is stored before the hand-over. Returns how many downloads were handed over.
///
/// # Errors
/// The error of the store.
pub async fn recover(
    store: &dyn DownloadStore,
    supervisor: &Supervisor,
    files: &dyn Files,
) -> Result<usize, StoreError> {
    let stored = store.load().await?;
    let count = stored.len();
    for (snapshot, mark) in stored {
        let step = match published(files, &snapshot, mark.as_ref()).await {
            Some(size) => completed(snapshot, mark, size),
            None => step(snapshot, mark),
        };
        if step.changed {
            let event = step.event.as_ref();
            store
                .save(&step.snapshot, step.mark.as_ref(), event)
                .await?;
        }
        supervisor.adopt(step.snapshot, step.mark).await;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;
    use tokio::sync::broadcast;
    use xd_core::control::{Events, Failure, Page, Plan, Query, Target};
    use xd_core::resume::SavedPiece;
    use xd_core::source::{Probe, Request};
    use xd_core::supervisor::{Report, Work};
    use xd_platform_files::DiskFiles;

    use super::*;
    use crate::store::SqliteDownloads;

    fn piece(start: u64, end: u64, done: u64) -> SavedPiece {
        SavedPiece { start, end, done }
    }

    fn mark(size: Option<u64>, pieces: Vec<SavedPiece>) -> Mark {
        Mark {
            version: 1,
            validator: None,
            size,
            modified: None,
            pieces,
        }
    }

    fn download(number: u32, state: State, desired: Desired) -> Snapshot {
        Snapshot {
            id: format!("dl_{number:026}"),
            name: format!("file{number}.bin"),
            target: Target::default(),
            request: Request {
                link: format!("https://host{number}.example/f.bin"),
                ..Request::default()
            },
            desired,
            state,
            hold: None,
            paused_by: None,
            done: 100,
            size: Some(1000),
            owner: "local".into(),
            by: "user".into(),
            group: None,
            plan: Plan::default(),
            failure: None,
            added_at: i64::from(number),
            revision: 1,
        }
    }

    /// A transfer side that opens the download, tells that the workers are there, and never ends it.
    struct Endless(Arc<tokio::sync::Notify>);

    #[async_trait]
    impl Work for Endless {
        async fn probe(&self, _: &Snapshot) -> Result<Probe, Failure> {
            Ok(Probe {
                items: vec![],
                resumable: true,
            })
        }
        async fn load(
            &self,
            _: &Snapshot,
            _: Probe,
            _: Option<Mark>,
            _: xd_core::control::Stop,
            _: Report,
        ) {
            self.0.notify_one();
        }
        async fn progress(&self, _: &Snapshot) -> Option<(u64, Mark)> {
            None
        }
        async fn publish(&self, _: &Snapshot) -> Result<(), Failure> {
            Ok(())
        }
    }

    fn no_files() -> DiskFiles {
        DiskFiles::new(Default::default())
    }

    async fn store(dir: &std::path::Path) -> Arc<SqliteDownloads> {
        let pool = xd_store_kit::open(&dir.join("engine.db")).await.unwrap();
        Arc::new(SqliteDownloads::open(pool).await.unwrap())
    }

    fn supervisor(store: &Arc<SqliteDownloads>, started: &Arc<tokio::sync::Notify>) -> Supervisor {
        let events = Events(broadcast::channel(16).0);
        Supervisor::new(store.clone(), Arc::new(Endless(started.clone())), events)
    }

    #[tokio::test]
    async fn the_transfer_side_of_the_test_does_nothing() {
        let one = download(1, State::Queued, Desired::Running);
        assert!(Endless(Arc::default()).progress(&one).await.is_none());
        assert_eq!(Endless(Arc::default()).publish(&one).await, Ok(()));
    }

    #[test]
    fn a_state_after_a_restart_follows_the_wish() {
        use Desired::{Paused, Running};
        use State::{Completed, Failed, Held, Paused as Stopped, Queued, Running as Busy};
        let rows = [
            (Busy, Running, Queued),
            (Busy, Paused, Stopped),
            (Queued, Running, Queued),
            (Queued, Paused, Stopped),
            (Held, Running, Held),
            (Held, Paused, Held),
            (Stopped, Running, Stopped),
            (Stopped, Paused, Stopped),
            (Completed, Running, Completed),
            (Failed, Paused, Failed),
        ];
        for (state, desired, want) in rows {
            assert_eq!(after_restart(state, desired), want, "{state:?} {desired:?}");
        }
    }

    #[test]
    fn a_mark_is_sane_when_sorted_apart_and_inside_the_size() {
        assert!(mark_is_sane(&mark(Some(100), vec![])));
        let good = vec![piece(0, 10, 10), piece(10, 20, 0), piece(30, 100, 5)];
        assert!(mark_is_sane(&mark(Some(100), good.clone())));
        assert!(mark_is_sane(&mark(None, good)));
        // The size is not known: the end may be anywhere.
        assert!(mark_is_sane(&mark(None, vec![piece(0, u64::MAX, 1)])));
    }

    #[test]
    fn a_mark_that_makes_no_sense_is_not_sane() {
        let bad = [
            (Some(100), vec![piece(0, 20, 0), piece(10, 30, 0)]),
            (Some(100), vec![piece(20, 30, 0), piece(0, 10, 0)]),
            (Some(100), vec![piece(0, 10, 11)]),
            (Some(100), vec![piece(u64::MAX, u64::MAX, 1)]),
            (Some(100), vec![piece(90, 101, 0)]),
        ];
        for (size, pieces) in bad {
            assert!(!mark_is_sane(&mark(size, pieces.clone())), "{pieces:?}");
        }
    }

    #[tokio::test]
    async fn one_running_one_paused_and_one_failed_download_go_on_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path()).await;
        let ok = mark(Some(1000), vec![piece(0, 500, 100)]);
        for (n, state, desired) in [
            (1, State::Running, Desired::Running),
            (2, State::Paused, Desired::Paused),
            (3, State::Failed, Desired::Running),
        ] {
            store
                .put(&download(n, state, desired), Some(&ok), None)
                .await
                .unwrap();
        }
        let started = Arc::default();
        let supervisor = supervisor(&store, &started);
        assert_eq!(recover(&*store, &supervisor, &no_files()).await, Ok(3));
        let wait = std::time::Duration::from_secs(20);
        tokio::time::timeout(wait, started.notified())
            .await
            .unwrap();
        assert_eq!(
            supervisor
                .state(&download(1, State::Running, Desired::Running).id)
                .await,
            Some(State::Running)
        );
        let states = |n| download(n, State::Queued, Desired::Running).id;
        assert_eq!(supervisor.state(&states(2)).await, Some(State::Paused));
        assert_eq!(supervisor.state(&states(3)).await, Some(State::Failed));
        let kept = store.one(&states(2)).await.unwrap().unwrap();
        assert_eq!((kept.state, kept.revision), (State::Paused, 1));
    }

    #[tokio::test]
    async fn recovery_that_finishes_a_published_download_saves_no_cookie_header() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("downloads");
        std::fs::create_dir(&folder).unwrap();
        let mut one = download(1, State::Running, Desired::Running);
        one.target.root = "downloads".into();
        one.request.headers = vec![
            ("Cookie".into(), "private-session".into()),
            ("Authorization".into(), "Bearer private".into()),
            ("User-Agent".into(), "Browser/1".into()),
        ];
        std::fs::write(folder.join(&one.name), vec![0; 100]).unwrap();

        let store = store(dir.path()).await;
        store
            .put(&one, Some(&mark(Some(100), vec![piece(0, 100, 100)])), None)
            .await
            .unwrap();
        let files = DiskFiles::new(BTreeMap::from([("downloads".to_owned(), folder)]));
        let supervisor = supervisor(&store, &Arc::default());

        assert_eq!(recover(&*store, &supervisor, &files).await, Ok(1));
        let saved = store.one(&one.id).await.unwrap().unwrap();
        assert_eq!(saved.state, State::Completed);
        assert_eq!(
            saved.request.headers,
            [("User-Agent".into(), "Browser/1".into())]
        );
    }

    #[tokio::test]
    async fn a_running_download_that_the_user_paused_is_stored_as_paused() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path()).await;
        let one = download(1, State::Running, Desired::Paused);
        store.put(&one, None, None).await.unwrap();
        let started = Arc::default();
        let supervisor = supervisor(&store, &started);
        assert_eq!(recover(&*store, &supervisor, &no_files()).await, Ok(1));
        let now = store.one(&one.id).await.unwrap().unwrap();
        assert_eq!((now.state, now.revision), (State::Paused, 2));
        assert_eq!(supervisor.state(&one.id).await, Some(State::Paused));
        assert!(store.events().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_damaged_mark_starts_this_download_over_and_the_others_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let store = store(dir.path()).await;
        let ok = mark(Some(1000), vec![piece(0, 500, 100)]);
        let overlap = mark(Some(1000), vec![piece(0, 500, 100), piece(400, 900, 0)]);
        for (n, mark) in [(1, &ok), (2, &overlap), (3, &ok)] {
            let one = download(n, State::Paused, Desired::Paused);
            store.put(&one, Some(mark), None).await.unwrap();
        }
        let started = Arc::default();
        let supervisor = supervisor(&store, &started);
        assert_eq!(recover(&*store, &supervisor, &no_files()).await, Ok(3));
        let all = store.all().await.unwrap();
        let by = |n: u32| {
            let id = download(n, State::Queued, Desired::Running).id;
            all.iter().find(|(s, _)| s.id == id).cloned().unwrap()
        };
        assert_eq!(by(1).1, Some(ok.clone()));
        assert_eq!(by(3).1, Some(ok));
        let (hurt, none) = by(2);
        assert_eq!((none, hurt.done, hurt.revision), (None, 0, 2));
        assert_eq!((by(1).0.done, by(1).0.revision), (100, 1));
        let events = store.events().await.unwrap();
        assert_eq!(events.first(), Some(&damaged(&hurt.id)));
        assert_eq!(events.len(), 1);
    }

    /// A store that fails where it is told to.
    struct Broken {
        rows: Vec<(Snapshot, Option<Mark>)>,
        load: bool,
        saved: Mutex<usize>,
    }

    #[async_trait]
    impl DownloadStore for Broken {
        async fn save(
            &self,
            _: &Snapshot,
            _: Option<&Mark>,
            _: Option<&Event>,
        ) -> Result<(), StoreError> {
            *self.saved.lock().unwrap() += 1;
            Err(StoreError::Full)
        }
        async fn load(&self) -> Result<Vec<(Snapshot, Option<Mark>)>, StoreError> {
            if self.load {
                Err(StoreError::Busy)
            } else {
                Ok(self.rows.clone())
            }
        }
        async fn list(&self, _: &Query) -> Result<Page, StoreError> {
            Err(StoreError::Busy)
        }
        async fn remove(&self, _: &str, _: &Event) -> Result<(), StoreError> {
            Err(StoreError::Busy)
        }
        async fn events(&self) -> Result<Vec<Event>, StoreError> {
            Ok(vec![])
        }
    }

    #[tokio::test]
    async fn the_error_of_the_store_stops_the_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let hold = store(dir.path()).await;
        let supervisor = supervisor(&hold, &Arc::default());
        let rows = vec![(download(1, State::Running, Desired::Running), None)];
        let load = Broken {
            rows: vec![],
            load: true,
            saved: Mutex::new(0),
        };
        assert_eq!(
            recover(&load, &supervisor, &no_files()).await,
            Err(StoreError::Busy)
        );
        let save = Broken {
            rows,
            load: false,
            saved: Mutex::new(0),
        };
        assert_eq!(
            recover(&save, &supervisor, &no_files()).await,
            Err(StoreError::Full)
        );
        assert_eq!(*save.saved.lock().unwrap(), 1);
        assert_eq!(
            save.list(&Query::default()).await.err(),
            Some(StoreError::Busy)
        );
        assert_eq!(
            save.remove("a", &Event::Removed { id: "a".into() }).await,
            Err(StoreError::Busy)
        );
        assert_eq!(save.events().await, Ok(vec![]));
    }
}
