use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::Path;

use bytes::Bytes;
use xd_core::files::FileHandle;

use super::*;
use crate::reserve::BLOCK;

/// A write through a read only handle is refused as access denied on Windows and as a bad handle elsewhere.
const READ_ONLY_HANDLE: &str = if cfg!(windows) {
    "disk.denied"
} else {
    "disk.failed"
};

fn code(failure: &Failure) -> &str {
    &failure.code
}

#[test]
fn translates_system_errors_to_codes() {
    for (kind, expected) in [
        (ErrorKind::PermissionDenied, "disk.denied"),
        (ErrorKind::NotFound, "disk.folder_missing"),
        (ErrorKind::AlreadyExists, "file.exists"),
        (ErrorKind::StorageFull, "disk.full"),
        (ErrorKind::QuotaExceeded, "disk.full"),
        (ErrorKind::ReadOnlyFilesystem, "disk.denied"),
        (ErrorKind::Other, "disk.failed"),
    ] {
        assert_eq!(code(&io_failure(io::Error::from(kind))), expected);
    }
}

#[test]
fn a_full_disk_says_how_many_bytes_are_missing() {
    let error = io::Error::from(ErrorKind::StorageFull);
    let known = classify(&error, "d", Some(4096));
    assert_eq!(
        known.values.get("missing_bytes").map(String::as_str),
        Some("4096")
    );
    let unknown = io_failure(error);
    assert_eq!(
        unknown.values.get("missing_bytes").map(String::as_str),
        Some("1")
    );
}

#[test]
fn only_plain_names_are_accepted() {
    for value in ["../x", "/etc/x", "a/../../x", "a\\b", "", ".", "./"] {
        assert_eq!(
            code(&split_place(value).expect_err(value)),
            "disk.outside",
            "{value}"
        );
    }
    let (folder, name) = split_place("./a/b/c.bin").expect("plain");
    assert_eq!(folder, Path::new("a").join("b"));
    assert_eq!(name, "c.bin");
}

#[test]
fn an_unknown_folder_is_missing() {
    let files = DiskFiles::new(BTreeMap::new());
    let at = Place {
        root: "d".to_owned(),
        path: "a".to_owned(),
    };
    assert_eq!(
        code(&files.real_path(&at).expect_err("root")),
        "disk.folder_missing"
    );
}

#[test]
fn a_poisoned_lock_still_serves_the_folders() {
    let folder = std::env::temp_dir();
    let files = DiskFiles::new(BTreeMap::from([("d".to_owned(), folder.clone())]));
    std::thread::scope(|scope| {
        let _ = scope
            .spawn(|| {
                let _guard = files.roots.write().expect("lock");
                panic!("poison the lock");
            })
            .join();
    });
    assert_eq!(files.root_path("d").expect("folder"), folder);
}

fn read_only_handle(name: &str) -> (DiskHandle, PathBuf) {
    let path = std::env::temp_dir().join(format!("xd-files-unit-{}-{name}", std::process::id()));
    fs::write(&path, b"data").expect("file");
    let file = File::open(&path).expect("read only");
    (
        DiskHandle {
            file: Mutex::new(file),
            path: path.clone(),
            folder: "d".to_owned(),
        },
        path,
    )
}

#[tokio::test]
async fn a_failed_write_is_translated_and_a_poisoned_handle_still_works() {
    let (handle, path) = read_only_handle("write");
    std::thread::scope(|scope| {
        let _ = scope
            .spawn(|| {
                let _guard = handle.file.lock().expect("lock");
                panic!("poison the lock");
            })
            .join();
    });
    let failure = handle
        .write_at(0, Bytes::from_static(b"x"))
        .await
        .expect_err("read only");
    assert_eq!(code(&failure), READ_ONLY_HANDLE);
    assert_eq!(
        handle.read_at(1, 2).await.expect("read"),
        Bytes::from_static(b"at")
    );
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn a_reservation_that_the_system_refuses_is_translated() {
    let (handle, path) = read_only_handle("reserve");
    let file = handle.file.lock().expect("lock");
    assert_eq!(
        code(&reserve(&file, 10).expect_err("read only")),
        READ_ONLY_HANDLE
    );
    drop(file);
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn free_space_of_a_missing_folder_is_zero() {
    assert_eq!(free_space(Path::new("xd-files-missing/a")), 0);
}

#[test]
fn classify_names_the_folder_but_never_a_path() {
    let gone = classify(&io::Error::from(ErrorKind::NotFound), "d", None);
    assert_eq!(gone.values.get("folder").map(String::as_str), Some("d"));
    let nameless = classify(&io::Error::from(ErrorKind::NotFound), "", None);
    assert!(nameless.values.is_empty());
}

#[test]
fn missing_space_keeps_the_reserve() {
    assert_eq!(missing_space(50, 300, 200), None);
    assert_eq!(missing_space(100, 300, 200), None);
    assert_eq!(missing_space(101, 300, 200), Some(1));
    assert_eq!(missing_space(150, 0, 200), Some(350));
    assert_eq!(missing_space(u64::MAX, 1, 200), Some(u64::MAX - 1));
}

#[test]
fn free_space_is_read_at_the_start_of_each_block() {
    assert!(starts_block(0, 1));
    assert!(!starts_block(1, 10));
    assert!(starts_block(1, BLOCK));
    assert!(starts_block(BLOCK, 1));
    assert!(!starts_block(BLOCK - 10, 10));
}

#[tokio::test]
async fn a_folder_that_is_gone_stops_the_next_write() {
    let root = std::env::temp_dir().join(format!("xd-files-gone-{}", std::process::id()));
    let sub = root.join("sub");
    fs::create_dir_all(&sub).expect("folder");
    let files = DiskFiles::new(BTreeMap::from([("d".to_owned(), root.clone())]));
    let at = Place {
        root: "d".to_owned(),
        path: "sub/a.part".to_owned(),
    };
    let handle = files.create(&at, Some(4)).await.expect("create");
    handle
        .write_at(0, Bytes::from_static(b"ab"))
        .await
        .expect("first");
    fs::remove_file(sub.join("a.part")).expect("delete file");
    let missing_file = handle
        .write_at(2, Bytes::from_static(b"cd"))
        .await
        .expect_err("file gone");
    assert_eq!(code(&missing_file), "disk.folder_missing");
    fs::remove_dir_all(&sub).expect("delete");
    let failure = handle
        .write_at(2, Bytes::from_static(b"cd"))
        .await
        .expect_err("gone");
    assert_eq!(code(&failure), "disk.folder_missing");
    fs::remove_dir_all(root).expect("cleanup");
}

#[tokio::test]
async fn a_read_only_file_stops_the_next_write_and_progress_stays() {
    let root = std::env::temp_dir().join(format!("xd-files-ro-{}", std::process::id()));
    fs::create_dir_all(&root).expect("folder");
    let files = DiskFiles::new(BTreeMap::from([("d".to_owned(), root.clone())]));
    let at = Place {
        root: "d".to_owned(),
        path: "a.part".to_owned(),
    };
    let handle = files.create(&at, None).await.expect("create");
    handle
        .write_at(0, Bytes::from_static(b"ab"))
        .await
        .expect("first");
    let path = root.join("a.part");
    let writable = fs::metadata(&path).expect("meta").permissions();
    let mut locked = writable.clone();
    locked.set_readonly(true);
    fs::set_permissions(&path, locked).expect("lock");
    let failure = handle
        .write_at(2, Bytes::from_static(b"cd"))
        .await
        .expect_err("denied");
    assert_eq!(code(&failure), "disk.denied");
    fs::set_permissions(&path, writable).expect("unlock");
    let again = files.open(&at).await.expect("open");
    again
        .write_at(2, Bytes::from_static(b"cd"))
        .await
        .expect("continue");
    assert_eq!(
        again.read_at(0, 10).await.expect("read"),
        Bytes::from_static(b"abcd")
    );
    fs::remove_dir_all(root).expect("cleanup");
}

#[tokio::test]
async fn a_write_that_would_leave_less_than_the_reserve_stops_with_the_missing_bytes() {
    let root = std::env::temp_dir();
    let files = DiskFiles::new(BTreeMap::from([("d".to_owned(), root.clone())]));
    let free = files.free("d").await.expect("free");
    let path = root.join(format!("xd-files-reserve-{}", std::process::id()));
    let file = File::create(&path).expect("file");
    let handle = DiskHandle {
        file: Mutex::new(file),
        path: path.clone(),
        folder: "d".to_owned(),
    };
    let wanted = free.saturating_add(RESERVE);
    let failure = handle.check_room(wanted).expect_err("full");
    assert_eq!(code(&failure), "disk.full");
    let missing: u64 = failure.values["missing_bytes"].parse().expect("number");
    assert!(missing > 0);
    handle.check_room(1).expect("fits");
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn a_folder_is_made_with_the_folders_above_it_and_stays_inside_the_root() {
    let root = std::env::temp_dir().join(format!("xd-files-unit-{}-make", std::process::id()));
    fs::create_dir_all(&root).expect("root");
    let files = DiskFiles::new(BTreeMap::from([("d".to_owned(), root.clone())]));
    files.make_folder("d", "a/b").expect("made");
    assert!(root.join("a").join("b").is_dir());
    files.make_folder("d", "a/b").expect("made again");
    files.make_folder("d", "").expect("the root itself");
    for outside in ["../x", "/abs", "a\\b"] {
        let failure = files.make_folder("d", outside).expect_err(outside);
        assert_eq!(code(&failure), "disk.outside");
    }
    let unknown = files.make_folder("none", "a").expect_err("root");
    assert_eq!(code(&unknown), "disk.folder_missing");
    fs::write(root.join("file"), b"x").expect("file");
    assert!(files.make_folder("d", "file/inside").is_err());
    fs::remove_dir_all(&root).expect("clean");
}
