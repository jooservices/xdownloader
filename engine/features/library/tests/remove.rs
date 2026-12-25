//! A removed download can be put back while the undo time has not passed.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use async_trait::async_trait;
use xd_core::control::{Desired, Event, Page, Plan, Query, Snapshot, State, Target};
use xd_core::resume::{Mark, SavedPiece};
use xd_core::source::Request;
use xd_feature_library::{Removed, TrashedFile, remove_files, restore};
use xd_platform_files::{Disk, put_back};
use xd_test_kit::store_suite::{DownloadStore, StoreError};

const ID: &str = "dl_00000000000000000000000001";

fn sample(name: &str) -> Snapshot {
    Snapshot {
        id: ID.to_owned(),
        name: name.to_owned(),
        target: Target::default(),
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
        revision: 3,
    }
}

fn sample_mark() -> Mark {
    Mark {
        version: 1,
        validator: None,
        size: Some(4),
        modified: None,
        pieces: vec![SavedPiece {
            start: 0,
            end: 4,
            done: 4,
        }],
    }
}

fn removed(mark: Option<Mark>, trashed: Vec<TrashedFile>) -> Removed {
    Removed {
        snapshot: sample("a.bin"),
        mark,
        trashed,
    }
}

struct Memory {
    rows: Mutex<Vec<(Snapshot, Option<Mark>)>>,
    events: Mutex<Vec<Event>>,
    fail: Option<StoreError>,
}

impl Memory {
    fn new() -> Self {
        Self {
            rows: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
            fail: None,
        }
    }

    fn failing(error: StoreError) -> Self {
        Self {
            fail: Some(error),
            ..Self::new()
        }
    }
}

#[async_trait]
impl DownloadStore for Memory {
    async fn save(
        &self,
        snapshot: &Snapshot,
        mark: Option<&Mark>,
        event: Option<&Event>,
    ) -> Result<(), StoreError> {
        if let Some(error) = &self.fail {
            return Err(error.clone());
        }
        self.rows
            .lock()
            .expect("rows")
            .push((snapshot.clone(), mark.cloned()));
        if let Some(event) = event {
            self.events.lock().expect("events").push(event.clone());
        }
        Ok(())
    }

    async fn load(&self) -> Result<Vec<(Snapshot, Option<Mark>)>, StoreError> {
        Ok(self.rows.lock().expect("rows").clone())
    }

    async fn list(&self, _query: &Query) -> Result<Page, StoreError> {
        Ok(Page::default())
    }

    async fn remove(&self, id: &str, event: &Event) -> Result<(), StoreError> {
        self.rows
            .lock()
            .expect("rows")
            .retain(|(row, _)| row.id != id);
        self.events.lock().expect("events").push(event.clone());
        Ok(())
    }

    async fn events(&self) -> Result<Vec<Event>, StoreError> {
        Ok(self.events.lock().expect("events").clone())
    }
}

fn folder(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("xd-remove-{name}-{}", std::process::id()));
    fs::create_dir_all(&path).expect("folder");
    path
}

#[tokio::test]
async fn undo_within_the_time_puts_the_row_and_the_file_back() {
    let dir = folder("undo");
    let path = dir.join("a.bin");
    fs::write(&path, b"same").expect("file");
    let disk = Disk::of(&path);
    let trashed = remove_files(&disk, std::slice::from_ref(&path), "trash").expect("trash");
    assert!(!path.exists());
    let mark = sample_mark();
    let store = Memory::new();
    let row = removed(Some(mark.clone()), Vec::new());
    store
        .save(&row.snapshot, Some(&mark), None)
        .await
        .expect("save");
    store
        .remove(&row.snapshot.id, &Event::Removed { id: ID.to_owned() })
        .await
        .expect("remove");
    assert!(store.load().await.expect("empty").is_empty());
    thread::sleep(Duration::from_secs(5));
    restore(removed(Some(mark.clone()), trashed), &store)
        .await
        .expect("undo");
    assert_eq!(fs::read(&path).expect("bytes"), b"same");
    let loaded = store.load().await.expect("load");
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].0.id, ID);
    assert_eq!(loaded[0].0.name, "a.bin");
    assert_eq!(loaded[0].0.revision, 3);
    assert_eq!(loaded[0].1, Some(mark));
    let events = store.events().await.expect("events");
    assert!(events.contains(&Event::Changed {
        id: ID.to_owned(),
        revision: 3,
    }));
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_disk_without_a_bin_asks_before_it_deletes() {
    let dir = folder("ask");
    let path = dir.join("a.bin");
    fs::write(&path, b"same").expect("file");
    let disk = Disk::unavailable();
    let error = remove_files(&disk, std::slice::from_ref(&path), "trash").expect_err("ask");
    assert_eq!(error.code, "trash.unavailable");
    assert_eq!(fs::read(&path).expect("stays"), b"same");
    let gone = remove_files(&disk, std::slice::from_ref(&path), "delete").expect("delete");
    assert!(gone.is_empty());
    assert!(!path.exists());
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_missing_path_and_an_unknown_word_are_refused() {
    let dir = folder("words");
    let one = dir.join("one.bin");
    fs::write(&one, b"one").expect("one");
    let ready = Disk::ready();
    let missing =
        remove_files(&ready, &[one.clone(), dir.join("gone.bin")], "trash").expect_err("missing");
    assert_eq!(missing.code, "disk.denied");
    assert_eq!(fs::read(&one).expect("stays"), b"one");
    let invalid = remove_files(&ready, std::slice::from_ref(&one), "keep").expect_err("word");
    assert_eq!(invalid.code, "link.invalid");
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn an_empty_list_follows_the_disk() {
    let ready = Disk::ready();
    let none = remove_files(&ready, &[], "trash").expect("empty");
    assert!(none.is_empty());
    let refused = remove_files(&Disk::unavailable(), &[], "trash").expect_err("no bin");
    assert_eq!(refused.code, "trash.unavailable");
}

#[tokio::test]
async fn two_files_come_back_and_can_then_be_deleted() {
    let dir = folder("pair");
    let one = dir.join("one.bin");
    let two = dir.join("two.bin");
    fs::write(&one, b"one").expect("one");
    fs::write(&two, b"two").expect("two");
    let ready = Disk::ready();
    let trashed = remove_files(&ready, &[one.clone(), two.clone()], "trash").expect("both");
    assert_eq!(trashed.len(), 2);
    assert!(!one.exists());
    let store = Memory::new();
    restore(removed(None, trashed), &store).await.expect("back");
    assert_eq!(fs::read(&one).expect("one"), b"one");
    assert_eq!(fs::read(&two).expect("two"), b"two");
    let loaded = store.load().await.expect("row");
    assert!(loaded.iter().all(|row| row.1.is_none()));
    let deleted = remove_files(&ready, &[one.clone(), two.clone()], "delete").expect("delete");
    assert!(deleted.is_empty());
    let error = remove_files(&ready, std::slice::from_ref(&one), "delete").expect_err("gone");
    assert_eq!(error.code, "disk.folder_missing");
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_file_that_cannot_come_back_does_not_write_the_row() {
    let dir = folder("miss");
    let path = dir.join("a.bin");
    fs::write(&path, b"same").expect("file");
    let store = Memory::new();
    let error = restore(
        removed(
            None,
            vec![TrashedFile {
                from: path.clone(),
                id: "xd-no-such-trash-id".into(),
            }],
        ),
        &store,
    )
    .await
    .expect_err("id");
    assert_eq!(error.code, "disk.folder_missing");
    assert!(store.load().await.expect("empty").is_empty());
    assert_eq!(fs::read(&path).expect("stays"), b"same");
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn the_second_file_stops_the_row_when_it_cannot_come_back() {
    let dir = folder("half");
    let first = dir.join("a.bin");
    let second = dir.join("b.bin");
    fs::write(&first, b"one").expect("one");
    fs::write(&second, b"two").expect("two");
    let trashed =
        remove_files(&Disk::ready(), &[first.clone(), second.clone()], "trash").expect("trash");
    let store = Memory::new();
    let broken = vec![
        trashed[0].clone(),
        TrashedFile {
            from: second.clone(),
            id: "xd-no-such-trash-id".into(),
        },
    ];
    let error = restore(removed(None, broken), &store)
        .await
        .expect_err("second");
    assert_eq!(error.code, "disk.folder_missing");
    assert_eq!(fs::read(&first).expect("back"), b"one");
    assert!(!second.exists());
    assert!(store.load().await.expect("empty").is_empty());
    put_back(&second, &trashed[1].id).expect("cleanup");
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_full_store_reports_one_missing_byte() {
    let store = Memory::failing(StoreError::Full);
    let failure = restore(removed(None, Vec::new()), &store)
        .await
        .expect_err("store");
    assert_eq!(failure.code, "disk.full");
    assert_eq!(failure.values["missing_bytes"], "1");
}

#[tokio::test]
async fn other_store_errors_keep_their_code() {
    let cases = [
        (StoreError::Busy, "store.busy"),
        (StoreError::Damaged("x".into()), "store.damaged"),
        (
            StoreError::Newer {
                found: 2,
                supported: 1,
            },
            "store.newer",
        ),
        (StoreError::Sql("x".into()), "store.failed"),
    ];
    for (error, code) in cases {
        let failure = restore(removed(None, Vec::new()), &Memory::failing(error))
            .await
            .expect_err("store");
        assert_eq!(failure.code, code);
        assert!(failure.values.is_empty());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_directory_without_write_is_not_trashed() {
    let dir = folder("lock");
    let path = dir.join("a.bin");
    fs::write(&path, b"stay").expect("file");
    let _reset = Reset(&dir);
    set_mode(&dir, 0o555);
    let error =
        remove_files(&Disk::ready(), std::slice::from_ref(&path), "trash").expect_err("locked");
    set_mode(&dir, 0o755);
    assert_eq!(fs::read(&path).expect("stays"), b"stay");
    assert_eq!(error.code, "disk.denied");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
struct Reset<'a>(&'a std::path::Path);

#[cfg(unix)]
impl Drop for Reset<'_> {
    fn drop(&mut self) {
        set_mode(self.0, 0o755);
    }
}

#[cfg(unix)]
fn set_mode(path: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    let mut perms = meta.permissions();
    perms.set_mode(mode);
    let _ = fs::set_permissions(path, perms);
}
