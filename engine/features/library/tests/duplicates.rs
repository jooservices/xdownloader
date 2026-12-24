//! The search for files with the same content, on real files in a temporary folder.

use std::fs;
use std::path::Path;

use tempfile::TempDir;
use tokio::sync::watch;
use xd_core::control::Stop;
use xd_feature_library::{Record, groups, prepare};

fn write(dir: &Path, name: &str, content: &[u8]) -> Record {
    let path = dir.join(name);
    fs::write(&path, content).unwrap();
    Record {
        id: name.to_owned(),
        path,
        size: content.len() as u64,
    }
}

fn running() -> (watch::Sender<bool>, Stop) {
    let (tx, rx) = watch::channel(false);
    (tx, Stop(rx))
}

fn body(len: usize, change_at: Option<usize>) -> Vec<u8> {
    let mut data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    if let Some(at) = change_at {
        data[at] ^= 0xff;
    }
    data
}

#[tokio::test]
async fn equal_content_under_two_names_is_one_group_and_both_stay() {
    let dir = TempDir::new().unwrap();
    let data = body(300_000, None);
    let a = write(dir.path(), "a.iso", &data);
    let copy = write(dir.path(), "copy.iso", &data);
    let other = write(dir.path(), "other.iso", &body(10, None));
    let (_tx, stop) = running();
    let found = groups(&[a.clone(), other, copy.clone()], stop)
        .await
        .unwrap();
    assert_eq!(found, vec![vec!["a.iso".to_owned(), "copy.iso".to_owned()]]);
    assert!(a.path.exists() && copy.path.exists());
}

#[tokio::test]
async fn one_changed_byte_in_the_middle_is_in_no_group() {
    let dir = TempDir::new().unwrap();
    let one = write(dir.path(), "one.bin", &body(1_048_576, None));
    let two = write(dir.path(), "two.bin", &body(1_048_576, Some(524_288)));
    let (_tx, stop) = running();
    assert!(groups(&[one, two], stop).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_changed_edge_is_told_apart_before_the_hash() {
    let dir = TempDir::new().unwrap();
    let one = write(dir.path(), "one.bin", &body(200_000, None));
    let two = write(dir.path(), "two.bin", &body(200_000, Some(199_999)));
    let three = write(dir.path(), "three.bin", &body(200_000, Some(3)));
    let (_tx, stop) = running();
    assert!(groups(&[one, two, three], stop).await.unwrap().is_empty());
}

#[tokio::test]
async fn small_files_and_several_groups() {
    let dir = TempDir::new().unwrap();
    let files = [
        write(dir.path(), "a", b"same"),
        write(dir.path(), "b", b"same"),
        write(dir.path(), "c", b"also"),
        write(dir.path(), "d", b"also"),
        write(dir.path(), "e", b"same"),
        write(dir.path(), "f", b""),
    ];
    let (_tx, stop) = running();
    let found = groups(&files, stop).await.unwrap();
    assert_eq!(
        found,
        vec![
            vec!["a".to_owned(), "b".to_owned(), "e".to_owned()],
            vec!["c".to_owned(), "d".to_owned()]
        ]
    );
}

#[tokio::test]
async fn files_that_cannot_be_read_are_left_out() {
    let dir = TempDir::new().unwrap();
    let a = write(dir.path(), "a", b"same");
    let b = write(dir.path(), "b", b"same");
    let missing = Record {
        id: "gone".into(),
        path: dir.path().join("gone"),
        size: 4,
    };
    let folder = dir.path().join("folder");
    fs::create_dir(&folder).unwrap();
    let dir_record = Record {
        id: "folder".into(),
        path: folder,
        size: 4,
    };
    let (_tx, stop) = running();
    let found = groups(
        &[missing.clone(), dir_record.clone(), a.clone(), b.clone()],
        stop,
    )
    .await
    .unwrap();
    assert_eq!(found, vec![vec!["a".to_owned(), "b".to_owned()]]);
}

#[tokio::test]
async fn nothing_to_compare_gives_no_group() {
    let (_tx, stop) = running();
    assert!(groups(&[], stop).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_stop_ends_the_search_with_a_code() {
    let dir = TempDir::new().unwrap();
    let a = write(dir.path(), "a", b"same");
    let b = write(dir.path(), "b", b"same");
    let (tx, stop) = running();
    tx.send(true).unwrap();
    let failure = groups(&[a, b], stop).await.unwrap_err();
    assert_eq!(failure.code, "task.stopped");
}

#[tokio::test]
async fn the_table_for_the_filter_is_made() {
    let dir = TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("db.sqlite"))
        .await
        .unwrap();
    prepare(&pool).await.unwrap();
    let count: i64 = pool
        .write(|db| {
            db.execute(
                "INSERT INTO library_duplicate(download_id, group_no) VALUES ('dl_1', 1)",
                [],
            )?;
            Ok(db.query_row("SELECT COUNT(*) FROM library_duplicate", [], |r| r.get(0))?)
        })
        .await
        .unwrap();
    assert_eq!(count, 1);
}
