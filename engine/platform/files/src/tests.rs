use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::Path;

use bytes::Bytes;
use xd_core::files::FileHandle;

use super::*;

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
        (ErrorKind::Other, "disk.denied"),
    ] {
        assert_eq!(code(&io_failure(io::Error::from(kind))), expected);
    }
}

#[test]
fn a_full_disk_says_how_many_bytes_are_missing() {
    let error = io::Error::from(ErrorKind::StorageFull);
    let known = failure_with(&error, 4096);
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
    assert_eq!(code(&failure), "disk.denied");
    assert_eq!(
        handle.read_at(1, 2).await.expect("read"),
        Bytes::from_static(b"at")
    );
    handle.sync().await.expect("sync");
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn a_reservation_that_the_system_refuses_is_translated() {
    let (handle, path) = read_only_handle("reserve");
    let file = handle.file.lock().expect("lock");
    assert_eq!(
        code(&reserve(&file, 10).expect_err("read only")),
        "disk.denied"
    );
    drop(file);
    fs::remove_file(path).expect("cleanup");
}

#[test]
fn free_space_of_a_missing_folder_is_zero() {
    assert_eq!(free_space(Path::new("xd-files-missing/a")), 0);
}
