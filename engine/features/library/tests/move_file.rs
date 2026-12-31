//! A finished file moves to another folder and is never lost on the way.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tokio::sync::watch;
use xd_core::control::{Failure, Stop};
use xd_core::files::{FileHandle, Files, OnExisting, Place, Removal};
use xd_feature_library::{MOVE_SUFFIX, move_file, sweep_moves};
use xd_platform_files::DiskFiles;

/// Two allowed folders `a` and `b`; `apart` makes them behave like two disks.
struct Rig {
    dir: tempfile::TempDir,
    files: Apart,
}

struct Apart {
    inner: DiskFiles,
    apart: bool,
    /// Bytes that may be written to a copy before the engine "is killed".
    kill_after: Option<u64>,
    /// Writes a wrong byte, as a bad disk would.
    corrupt: bool,
    /// Refuses to remove anything in the folder `a`.
    sticky: bool,
    stop: watch::Sender<bool>,
}

fn rig(apart: bool) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut roots = BTreeMap::new();
    for id in ["a", "b"] {
        let path = dir.path().join(id);
        fs::create_dir_all(&path).unwrap();
        roots.insert(id.to_owned(), path);
    }
    let (stop, _) = watch::channel(false);
    Rig {
        dir,
        files: Apart {
            inner: DiskFiles::new(roots),
            apart,
            kill_after: None,
            corrupt: false,
            sticky: false,
            stop,
        },
    }
}

fn place(root: &str, path: &str) -> Place {
    Place {
        root: root.into(),
        path: path.into(),
    }
}

impl Rig {
    fn path(&self, root: &str, name: &str) -> PathBuf {
        self.dir.path().join(root).join(name)
    }

    fn stop(&self) -> Stop {
        Stop(self.files.stop.subscribe())
    }

    fn names(&self, root: &str) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.dir.path().join(root))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

struct Killed {
    inner: Box<dyn FileHandle>,
    left: std::sync::Mutex<u64>,
    corrupt: bool,
    stop: watch::Sender<bool>,
}

#[async_trait]
impl FileHandle for Killed {
    async fn write_at(&self, offset: u64, data: bytes::Bytes) -> Result<(), Failure> {
        let written = if self.corrupt {
            bytes::Bytes::from(vec![0xFF; data.len()])
        } else {
            data.clone()
        };
        self.inner.write_at(offset, written).await?;
        let mut left = self.left.lock().unwrap();
        *left = left.saturating_sub(data.len() as u64);
        if *left == 0 {
            let _ = self.stop.send(true);
        }
        Ok(())
    }
    async fn read_at(&self, offset: u64, len: u32) -> Result<bytes::Bytes, Failure> {
        self.inner.read_at(offset, len).await
    }
    async fn sync(&self) -> Result<(), Failure> {
        self.inner.sync().await
    }
}

#[async_trait]
impl Files for Apart {
    async fn create(&self, at: &Place, size: Option<u64>) -> Result<Box<dyn FileHandle>, Failure> {
        let handle = self.inner.create(at, size).await?;
        Ok(Box::new(Killed {
            inner: handle,
            left: std::sync::Mutex::new(self.kill_after.unwrap_or(u64::MAX)),
            corrupt: self.corrupt,
            stop: self.stop.clone(),
        }))
    }
    async fn open(&self, at: &Place) -> Result<Box<dyn FileHandle>, Failure> {
        self.inner.open(at).await
    }
    async fn publish(&self, from: &Place, to: &Place, rule: OnExisting) -> Result<Place, Failure> {
        if self.apart && from.root != to.root {
            return Err(Failure::new("disk.failed"));
        }
        self.inner.publish(from, to, rule).await
    }
    async fn remove(&self, at: &Place, how: Removal) -> Result<(), Failure> {
        if self.sticky && at.root == "a" {
            return Err(Failure::new("disk.denied"));
        }
        self.inner.remove(at, how).await
    }
    async fn free(&self, root: &str) -> Result<u64, Failure> {
        self.inner.free(root).await
    }
}

fn big(rig: &Rig, name: &str, len: usize) -> Vec<u8> {
    let bytes: Vec<u8> = (0..len).map(|n| (n % 251) as u8).collect();
    fs::write(rig.path("a", name), &bytes).unwrap();
    bytes
}

// AC3
#[tokio::test]
async fn ac3_a_move_on_the_same_disk_is_immediate_and_gives_the_new_place() {
    let rig = rig(false);
    let bytes = big(&rig, "a.bin", 4096);
    let began = Instant::now();
    let got = move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap();
    assert!(began.elapsed() < Duration::from_millis(100));
    assert_eq!(got, place("b", "a.bin"));
    assert_eq!(fs::read(rig.path("b", "a.bin")).unwrap(), bytes);
    assert!(rig.names("a").is_empty());
}

#[tokio::test]
async fn ac3_a_move_to_the_place_it_has_changes_nothing() {
    let rig = rig(false);
    let bytes = big(&rig, "a.bin", 10);
    let got = move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("a", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap();
    assert_eq!(got, place("a", "a.bin"));
    assert_eq!(fs::read(rig.path("a", "a.bin")).unwrap(), bytes);
}

#[tokio::test]
async fn ac3_a_taken_name_is_refused_and_both_files_stay() {
    let rig = rig(false);
    let bytes = big(&rig, "a.bin", 10);
    fs::write(rig.path("b", "a.bin"), b"other").unwrap();
    let failure = move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "file.exists");
    assert_eq!(fs::read(rig.path("a", "a.bin")).unwrap(), bytes);
    assert_eq!(fs::read(rig.path("b", "a.bin")).unwrap(), b"other");
}

#[tokio::test]
async fn ac3_a_missing_file_is_refused() {
    let rig = rig(false);
    let failure = move_file(
        &rig.files,
        &place("a", "no.bin"),
        &place("b", "no.bin"),
        rig.stop(),
    )
    .await
    .unwrap_err();
    assert_ne!(failure.code, "file.move_failed");
    assert!(rig.names("b").is_empty());
}

#[tokio::test]
async fn ac1_another_disk_copies_checks_renames_and_deletes_the_old_one() {
    let rig = rig(true);
    let bytes = big(&rig, "a.bin", 3 * 1024 * 1024 + 17);
    let got = move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap();
    assert_eq!(got, place("b", "a.bin"));
    assert_eq!(fs::read(rig.path("b", "a.bin")).unwrap(), bytes);
    assert!(rig.names("a").is_empty());
    assert_eq!(rig.names("b"), ["a.bin"]);
}

#[tokio::test]
async fn ac1_an_empty_file_moves_to_another_disk() {
    let rig = rig(true);
    big(&rig, "a.bin", 0);
    move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap();
    assert_eq!(fs::read(rig.path("b", "a.bin")).unwrap(), b"");
}

#[tokio::test]
async fn ac1_an_interrupted_copy_leaves_the_old_file_whole_and_no_half_file() {
    let mut rig = rig(true);
    let bytes = big(&rig, "a.bin", 4 * 1024 * 1024);
    rig.files.kill_after = Some(1024 * 1024);
    let failure = move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "file.move_failed");
    assert_eq!(
        failure.values.get("reason").map(String::as_str),
        Some("stopped")
    );
    assert_eq!(fs::read(rig.path("a", "a.bin")).unwrap(), bytes);
    assert!(rig.names("b").is_empty());
}

#[tokio::test]
async fn ac1_a_taken_name_on_another_disk_is_refused_and_nothing_is_copied() {
    let rig = rig(true);
    let bytes = big(&rig, "a.bin", 100);
    fs::write(rig.path("b", "a.bin"), b"other").unwrap();
    let failure = move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "file.exists");
    assert_eq!(fs::read(rig.path("a", "a.bin")).unwrap(), bytes);
    assert_eq!(rig.names("b"), ["a.bin"]);
}

#[tokio::test]
async fn ac1_a_missing_source_on_another_disk_is_a_failed_move_without_a_temporary_copy() {
    let rig = rig(true);
    let failure = move_file(
        &rig.files,
        &place("a", "no.bin"),
        &place("b", "no.bin"),
        rig.stop(),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "file.move_failed");
    assert!(rig.names("b").is_empty());
}

#[tokio::test]
async fn ac1_a_temporary_copy_left_by_a_kill_is_swept_and_a_whole_file_is_not() {
    let rig = rig(true);
    fs::create_dir_all(rig.path("b", "sub")).unwrap();
    fs::write(rig.path("b", &format!("a.bin{MOVE_SUFFIX}")), b"half").unwrap();
    fs::write(rig.path("b", &format!("sub/c.bin{MOVE_SUFFIX}")), b"half").unwrap();
    fs::write(rig.path("b", "keep.bin"), b"whole").unwrap();
    let removed = sweep_moves(&rig.files.inner);
    assert_eq!(removed, 2);
    assert_eq!(rig.names("b"), ["keep.bin", "sub"]);
    assert!(
        Path::new(&rig.path("b", "sub"))
            .read_dir()
            .unwrap()
            .next()
            .is_none()
    );
}

#[tokio::test]
async fn ac1_a_leftover_temporary_copy_does_not_block_the_next_move() {
    let rig = rig(true);
    let bytes = big(&rig, "a.bin", 100);
    fs::write(rig.path("b", &format!("a.bin{MOVE_SUFFIX}")), b"half").unwrap();
    move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap();
    assert_eq!(fs::read(rig.path("b", "a.bin")).unwrap(), bytes);
    assert_eq!(rig.names("b"), ["a.bin"]);
}

#[tokio::test]
async fn ac1_a_copy_that_differs_is_refused_and_removed() {
    let mut rig = rig(true);
    let bytes = big(&rig, "a.bin", 1000);
    rig.files.corrupt = true;
    let failure = move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "file.move_failed");
    assert_eq!(
        failure.values.get("reason").map(String::as_str),
        Some("checksum")
    );
    assert_eq!(fs::read(rig.path("a", "a.bin")).unwrap(), bytes);
    assert!(rig.names("b").is_empty());
}

#[tokio::test]
async fn ac1_an_old_file_that_cannot_go_keeps_its_place_and_the_copy_goes() {
    let mut rig = rig(true);
    let bytes = big(&rig, "a.bin", 1000);
    rig.files.sticky = true;
    let failure = move_file(
        &rig.files,
        &place("a", "a.bin"),
        &place("b", "a.bin"),
        rig.stop(),
    )
    .await
    .unwrap_err();
    assert_eq!(failure.code, "file.move_failed");
    assert_eq!(fs::read(rig.path("a", "a.bin")).unwrap(), bytes);
    assert!(rig.names("b").is_empty());
}
