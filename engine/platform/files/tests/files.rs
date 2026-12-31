use bytes::Bytes;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use xd_core::files::{Files, OnExisting, Place, Removal};
use xd_platform_files::DiskFiles;

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A unique folder `base` with the allowed root `base/root` and a sibling `base/outside`.
struct Folder {
    base: PathBuf,
    root: PathBuf,
}

impl Folder {
    fn new() -> Self {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let base = std::env::temp_dir().join(format!("xd-files-{}-{id}", std::process::id()));
        let root = base.join("root");
        fs::create_dir_all(&root).expect("create root");
        fs::create_dir_all(base.join("outside")).expect("create outside");
        Self { base, root }
    }

    fn files(&self) -> DiskFiles {
        DiskFiles::new(BTreeMap::from([("d".to_owned(), self.root.clone())]))
    }

    fn place(&self, path: &str) -> Place {
        Place {
            root: "d".to_owned(),
            path: path.to_owned(),
        }
    }

    fn outside(&self) -> PathBuf {
        self.base.join("outside")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) {
    std::os::unix::fs::symlink(target, at).expect("symlink");
}

#[cfg(windows)]
fn link(target: &Path, at: &Path) {
    if target.is_dir() {
        std::os::windows::fs::symlink_dir(target, at).expect("symlink");
    } else {
        std::os::windows::fs::symlink_file(target, at).expect("symlink");
    }
}

async fn publish(
    folder: &Folder,
    from: &str,
    to: &str,
    rule: OnExisting,
) -> Result<Place, xd_core::control::Failure> {
    folder
        .files()
        .publish(&folder.place(from), &folder.place(to), rule)
        .await
}

async fn failure_of<T>(
    result: impl Future<Output = Result<T, xd_core::control::Failure>>,
) -> String {
    result.await.map(|_| ()).expect_err("a failure").code
}

#[tokio::test]
async fn create_write_sync_open_and_read() {
    let folder = Folder::new();
    let files = folder.files();
    let at = folder.place("sub/a.part");
    fs::create_dir(folder.root.join("sub")).expect("folder");
    let handle = files.create(&at, Some(10)).await.expect("create");
    handle
        .write_at(5, Bytes::from_static(b"56789"))
        .await
        .expect("write");
    handle
        .write_at(0, Bytes::from_static(b"01234"))
        .await
        .expect("write");
    handle.sync().await.expect("sync");
    drop(handle);

    let opened = files.open(&at).await.expect("open");
    assert_eq!(
        opened.read_at(2, 4).await.expect("read"),
        Bytes::from_static(b"2345")
    );
    assert_eq!(
        opened.read_at(8, 100).await.expect("read to the end"),
        Bytes::from_static(b"89")
    );
}

#[tokio::test]
async fn create_and_open_report_taken_and_missing_files() {
    let folder = Folder::new();
    let files = folder.files();
    fs::write(folder.root.join("a.part"), b"x").expect("file");
    assert_eq!(
        failure_of(files.create(&folder.place("a.part"), None)).await,
        "file.exists"
    );
    assert_eq!(
        failure_of(files.create(&folder.place("nope/a.part"), None)).await,
        "disk.folder_missing"
    );
    assert_eq!(
        failure_of(files.open(&folder.place("b.part"))).await,
        "disk.folder_missing"
    );
}

#[tokio::test]
async fn publish_gives_the_final_name_at_once() {
    let folder = Folder::new();
    let files = folder.files();
    fs::write(folder.root.join("a.part"), b"0123456789").expect("part file");

    let result = files
        .publish(
            &folder.place("a.part"),
            &folder.place("a.bin"),
            OnExisting::Ask,
        )
        .await
        .expect("publish");

    assert_eq!(result, folder.place("a.bin"));
    assert_eq!(
        fs::read(folder.root.join("a.bin")).expect("final"),
        b"0123456789"
    );
    assert!(!folder.root.join("a.part").exists());
}

#[tokio::test]
async fn publish_of_a_missing_file_is_reported() {
    let folder = Folder::new();
    let result = publish(&folder, "a.part", "a.bin", OnExisting::Ask).await;
    assert_eq!(result.expect_err("missing").code, "disk.folder_missing");
}

#[tokio::test]
async fn paths_that_leave_the_root_are_refused_and_nothing_is_written() {
    let folder = Folder::new();
    let files = folder.files();
    for path in ["../x", "/etc/x", "a/../../x", "../outside/x", "\\x"] {
        assert_eq!(
            failure_of(files.create(&folder.place(path), None)).await,
            "disk.outside",
            "{path}"
        );
    }
    assert!(!folder.base.join("x").exists());
    assert!(!folder.outside().join("x").exists());
}

#[tokio::test]
async fn links_that_leave_the_root_are_refused_and_nothing_is_written() {
    let folder = Folder::new();
    let files = folder.files();
    link(&folder.outside(), &folder.root.join("escape"));
    link(
        &folder.outside().join("missing"),
        &folder.root.join("dangling"),
    );
    fs::write(folder.outside().join("file"), b"secret").expect("outside file");
    link(
        &folder.outside().join("file"),
        &folder.root.join("shortcut"),
    );

    for path in ["escape/x", "dangling", "shortcut"] {
        assert_eq!(
            failure_of(files.create(&folder.place(path), Some(1))).await,
            "disk.outside",
            "{path}"
        );
    }
    assert!(!folder.outside().join("x").exists());
    assert!(!folder.outside().join("missing").exists());
    assert_eq!(
        fs::read(folder.outside().join("file")).expect("untouched"),
        b"secret"
    );
}

#[tokio::test]
async fn links_that_stay_inside_the_root_are_followed() {
    let folder = Folder::new();
    fs::create_dir(folder.root.join("inside")).expect("inner directory");
    link(&folder.root.join("inside"), &folder.root.join("link"));

    let handle = folder
        .files()
        .create(&folder.place("link/file.part"), None)
        .await
        .expect("inside link");
    drop(handle);
    assert!(folder.root.join("inside").join("file.part").exists());
}

#[tokio::test]
async fn real_path_stays_below_the_real_root() {
    let folder = Folder::new();
    let files = folder.files();
    let path = files
        .real_path(&folder.place("./a/../b.bin"))
        .expect_err("parent part");
    assert_eq!(path.code, "disk.outside");
    let resolved = files.real_path(&folder.place("b.bin")).expect("plain");
    assert!(resolved.starts_with(fs::canonicalize(&folder.root).expect("root")));
}

#[tokio::test]
async fn publish_applies_the_rule_when_the_name_is_taken() {
    let folder = Folder::new();
    for name in ["rename", "replace", "skip", "ask"] {
        fs::write(folder.root.join(format!("{name}.part")), b"new bytes!").expect("part");
    }
    fs::write(folder.root.join("a.bin"), b"old").expect("old file");

    let renamed = publish(&folder, "rename.part", "a.bin", OnExisting::Rename)
        .await
        .expect("rename");
    assert_eq!(renamed, folder.place("a (2).bin"));
    assert_eq!(
        fs::read(folder.root.join("a (2).bin")).expect("new"),
        b"new bytes!"
    );
    assert_eq!(fs::read(folder.root.join("a.bin")).expect("old"), b"old");

    let renamed_again = publish(&folder, "skip.part", "a.bin", OnExisting::Rename)
        .await
        .expect("rename again");
    assert_eq!(renamed_again, folder.place("a (3).bin"));
    fs::write(folder.root.join("skip.part"), b"new").expect("part again");

    let skipped = publish(&folder, "skip.part", "a.bin", OnExisting::Skip)
        .await
        .expect("skip");
    assert_eq!(skipped, folder.place("a.bin"));
    assert_eq!(fs::read(folder.root.join("a.bin")).expect("old"), b"old");
    assert!(folder.root.join("skip.part").exists());

    assert_eq!(
        publish(&folder, "ask.part", "a.bin", OnExisting::Ask)
            .await
            .expect_err("taken")
            .code,
        "file.exists"
    );
    assert_eq!(fs::read(folder.root.join("a.bin")).expect("old"), b"old");

    let replaced = publish(&folder, "replace.part", "a.bin", OnExisting::Replace)
        .await
        .expect("replace");
    assert_eq!(replaced, folder.place("a.bin"));
    assert_eq!(
        fs::read(folder.root.join("a.bin")).expect("new"),
        b"new bytes!"
    );
    assert!(!folder.root.join("replace.part").exists());
}

#[tokio::test]
async fn a_disk_that_cannot_hold_the_size_fails_with_the_missing_bytes() {
    let folder = Folder::new();
    let files = folder.files();
    let free = files.free("d").await.expect("free space");
    let wanted = free.saturating_add(2 * 1024 * 1024);

    let failure = files
        .create(&folder.place("big.part"), Some(wanted))
        .await
        .map(|_| ())
        .expect_err("disk full");

    assert_eq!(failure.code, "disk.full");
    let missing: u64 = failure.values["missing_bytes"].parse().expect("number");
    assert!(missing > 0);
    assert!(!folder.root.join("big.part").exists());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_write_to_a_full_disk_says_how_many_bytes_are_missing() {
    let files = DiskFiles::new(BTreeMap::from([("dev".to_owned(), PathBuf::from("/dev"))]));
    let at = Place {
        root: "dev".to_owned(),
        path: "full".to_owned(),
    };
    let handle = files.open(&at).await.expect("open /dev/full");

    let failure = handle
        .write_at(0, Bytes::from_static(b"data"))
        .await
        .expect_err("disk full");

    assert_eq!(failure.code, "disk.full");
    let missing: u64 = failure.values["missing_bytes"].parse().expect("number");
    assert!(missing > 0);
}

#[tokio::test]
async fn remove_deletes_or_recycles_a_file() {
    let folder = Folder::new();
    let files = folder.files();
    fs::write(folder.root.join("a.part"), b"data").expect("file");
    fs::write(folder.root.join("b.part"), b"data").expect("file");
    files
        .remove(&folder.place("a.part"), Removal::Delete)
        .await
        .expect("delete");
    files
        .remove(&folder.place("b.part"), Removal::Trash)
        .await
        .expect("trash");
    assert!(!folder.root.join("a.part").exists());
    assert!(!folder.root.join("b.part").exists());
    assert_eq!(
        failure_of(files.remove(&folder.place("a.part"), Removal::Delete)).await,
        "disk.folder_missing"
    );
    assert_eq!(
        failure_of(files.remove(&folder.place("a.part"), Removal::Trash)).await,
        "disk.denied"
    );
}

#[tokio::test]
async fn free_reports_the_space_of_an_allowed_folder() {
    let folder = Folder::new();
    let files = folder.files();
    assert!(files.free("d").await.expect("free space") > 0);
    assert_eq!(failure_of(files.free("other")).await, "disk.folder_missing");
    let gone = DiskFiles::new(BTreeMap::from([("d".to_owned(), folder.base.join("gone"))]));
    assert_eq!(failure_of(gone.free("d")).await, "disk.folder_missing");
}

#[tokio::test]
async fn publish_refuses_places_that_leave_the_root() {
    let folder = Folder::new();
    fs::write(folder.root.join("a.part"), b"data").expect("part file");
    fs::write(folder.outside().join("b.part"), b"data").expect("outside file");

    let to_outside = publish(&folder, "a.part", "../outside/a.bin", OnExisting::Rename);
    assert_eq!(
        to_outside.await.expect_err("destination").code,
        "disk.outside"
    );
    let from_outside = publish(&folder, "../outside/b.part", "b.bin", OnExisting::Rename);
    assert_eq!(from_outside.await.expect_err("source").code, "disk.outside");
    assert!(folder.root.join("a.part").exists());
    assert!(folder.outside().join("b.part").exists());
    assert!(!folder.outside().join("a.bin").exists());
}

#[tokio::test]
async fn publish_never_numbers_a_name_into_a_link_that_leaves_the_root() {
    let folder = Folder::new();
    fs::write(folder.root.join("a.part"), b"data").expect("part file");
    fs::write(folder.root.join("a.bin"), b"old").expect("old file");
    link(
        &folder.outside().join("missing"),
        &folder.root.join("a (2).bin"),
    );

    let result = publish(&folder, "a.part", "a.bin", OnExisting::Rename).await;

    assert_eq!(result.expect_err("link").code, "disk.outside");
    assert!(folder.root.join("a.part").exists());
    assert!(!folder.outside().join("missing").exists());
}

#[tokio::test]
async fn a_root_that_is_gone_is_a_missing_folder() {
    let folder = Folder::new();
    let gone = DiskFiles::new(BTreeMap::from([("d".to_owned(), folder.base.join("gone"))]));
    assert_eq!(
        failure_of(gone.create(&folder.place("a.part"), None)).await,
        "disk.folder_missing"
    );
}

#[test]
fn the_space_of_a_folder_is_free_and_total_bytes() {
    let folder = Folder::new();
    let (free, total) = xd_platform_files::space(&folder.root).expect("space");
    assert!(total > 0);
    assert!(free <= total);
}

#[test]
fn the_space_of_a_missing_folder_is_an_error() {
    let folder = Folder::new();
    assert!(xd_platform_files::space(&folder.root.join("missing")).is_err());
}

#[tokio::test]
async fn folders_can_be_added_and_taken_away() {
    let folder = Folder::new();
    let files = folder.files();
    files.add_root("r_1", folder.outside());
    let ids: Vec<String> = files.roots().into_iter().map(|(id, _)| id).collect();
    assert_eq!(ids, ["d", "r_1"]);
    assert!(files.free("r_1").await.is_ok());
    assert!(files.remove_root("r_1"));
    assert!(!files.remove_root("r_1"));
    assert!(files.free("r_1").await.is_err());
}

#[tokio::test]
async fn rename_finished_moves_swaps_and_chains_inside_the_root() {
    let folder = Folder::new();
    fs::write(folder.root.join("a.bin"), b"aaa").unwrap();
    fs::write(folder.root.join("b.bin"), b"bbb").unwrap();
    let files = folder.files();
    files
        .rename_finished(vec![
            (folder.place("a.bin"), folder.place("b.bin")),
            (folder.place("b.bin"), folder.place("a.bin")),
        ])
        .await
        .unwrap();
    assert_eq!(fs::read(folder.root.join("a.bin")).unwrap(), b"bbb");
    assert_eq!(fs::read(folder.root.join("b.bin")).unwrap(), b"aaa");

    fs::write(folder.root.join("c.bin"), b"ccc").unwrap();
    files
        .rename_finished(vec![
            (folder.place("a.bin"), folder.place("b.bin")),
            (folder.place("b.bin"), folder.place("c.bin")),
            (folder.place("c.bin"), folder.place("d.bin")),
        ])
        .await
        .unwrap();
    assert!(!folder.root.join("a.bin").exists());
    assert_eq!(fs::read(folder.root.join("b.bin")).unwrap(), b"bbb");
    assert_eq!(fs::read(folder.root.join("c.bin")).unwrap(), b"aaa");
    assert_eq!(fs::read(folder.root.join("d.bin")).unwrap(), b"ccc");
}

#[tokio::test]
async fn rename_finished_skips_a_file_that_keeps_its_name() {
    let folder = Folder::new();
    fs::write(folder.root.join("a.bin"), b"aaa").unwrap();
    folder
        .files()
        .rename_finished(vec![(folder.place("a.bin"), folder.place("a.bin"))])
        .await
        .unwrap();
    assert_eq!(fs::read(folder.root.join("a.bin")).unwrap(), b"aaa");
    let held = fs::read_dir(&folder.root).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("xdl-rename")
    });
    assert!(!held);
}

#[tokio::test]
async fn rename_finished_refuses_a_blocked_a_missing_or_an_outside_name() {
    let folder = Folder::new();
    fs::write(folder.root.join("a.bin"), b"aaa").unwrap();
    fs::write(folder.root.join("taken.bin"), b"old").unwrap();
    let files = folder.files();
    let blocked = files.rename_finished(vec![(folder.place("a.bin"), folder.place("taken.bin"))]);
    assert_eq!(failure_of(blocked).await, "file.exists");
    assert_eq!(fs::read(folder.root.join("a.bin")).unwrap(), b"aaa");

    let missing = files.rename_finished(vec![(folder.place("gone.bin"), folder.place("new.bin"))]);
    assert_eq!(failure_of(missing).await, "file.missing");
    assert!(!folder.root.join("new.bin").exists());

    let outside = files.rename_finished(vec![(
        folder.place("a.bin"),
        folder.place("../outside/a.bin"),
    )]);
    assert_eq!(failure_of(outside).await, "disk.outside");

    fs::write(folder.root.join("b.bin"), b"bbb").unwrap();
    let twice = files.rename_finished(vec![
        (folder.place("a.bin"), folder.place("same.bin")),
        (folder.place("b.bin"), folder.place("same.bin")),
    ]);
    assert_eq!(failure_of(twice).await, "file.exists");
    assert_eq!(fs::read(folder.root.join("b.bin")).unwrap(), b"bbb");
}

#[test]
fn sweep_deletes_the_files_with_the_suffix_in_every_folder_and_no_other() {
    let folder = Folder::new();
    let files = folder.files();
    fs::create_dir_all(folder.root.join("sub/deep")).expect("folders");
    for name in [
        "a.tmp",
        "keep.bin",
        "sub/b.tmp",
        "sub/deep/c.tmp",
        "sub/deep/keep.tmp.bin",
    ] {
        fs::write(folder.root.join(name), b"x").expect("file");
    }
    assert_eq!(files.sweep(".tmp"), 3);
    assert!(folder.root.join("keep.bin").is_file());
    assert!(folder.root.join("sub/deep/keep.tmp.bin").is_file());
    assert!(!folder.root.join("sub/b.tmp").exists());
    let gone = DiskFiles::new(BTreeMap::from([("d".to_owned(), folder.base.join("gone"))]));
    assert_eq!(gone.sweep(".tmp"), 0);
}
