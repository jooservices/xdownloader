//! `GET /downloads/{id}/content`: a file, or the part of it that is on the disk.
use std::path::Path;

use axum::http::Method;
use xd_core::control::{Snapshot, State};
use xd_core::resume::{Mark, SavedPiece};
use xd_runtime::http::available;

use crate::common::{Parts, Raw, Rig, answer_raw, request, rig_with, snapshot};

/// The byte at a place of the test files.
fn pattern(at: usize) -> u8 {
    u8::try_from(at % 251).expect("a byte")
}

fn bytes(from: usize, to: usize) -> Vec<u8> {
    (from..to).map(pattern).collect()
}

async fn rig() -> Rig {
    rig_with(Parts {
        real_disk: true,
        ..Parts::default()
    })
    .await
}

fn piece(start: u64, end: u64, done: u64) -> SavedPiece {
    SavedPiece { start, end, done }
}

fn mark(size: u64, pieces: Vec<SavedPiece>) -> Mark {
    Mark {
        version: 1,
        validator: None,
        size: Some(size),
        modified: None,
        pieces,
    }
}

fn write(folder: &Path, name: &str, data: &[u8]) {
    std::fs::write(folder.join(name), data).expect("a file");
}

/// A download of 10 MB of which the first million bytes are on the disk.
async fn unfinished(rig: &Rig) -> Snapshot {
    let mut download = snapshot(1, State::Running);
    download.name = "movie.bin".into();
    download.size = Some(10_000_000);
    download.done = 1_000_000;
    write(&rig.folder, "movie.bin.dang-tai", &bytes(0, 1_000_000));
    let marked = mark(10_000_000, vec![piece(0, 10_000_000, 1_000_000)]);
    rig.store
        .put(&download, Some(&marked), None)
        .await
        .expect("saved");
    download
}

async fn finished(rig: &Rig, name: &str, data: &[u8]) -> Snapshot {
    let mut download = snapshot(2, State::Completed);
    download.name = name.into();
    download.size = Some(data.len() as u64);
    download.done = data.len() as u64;
    write(&rig.folder, name, data);
    rig.store.put(&download, None, None).await.expect("saved");
    download
}

async fn content(rig: &Rig, download: &Snapshot, range: Option<&str>) -> Raw {
    let uri = format!("/api/v1/downloads/{}/content", download.id);
    let headers: Vec<(&str, &str)> = range.map(|r| ("range", r)).into_iter().collect();
    answer_raw(&rig.router, request(Method::GET, &uri, &headers, None)).await
}

#[tokio::test]
async fn ac2_a_part_that_is_on_the_disk_is_sent_with_206() {
    let rig = rig().await;
    let download = unfinished(&rig).await;
    let answer = content(&rig, &download, Some("bytes=0-99")).await;
    assert_eq!(answer.status, 206);
    assert_eq!(answer.bytes(), bytes(0, 100));
    assert_eq!(answer.header("content-range"), "bytes 0-99/10000000");
    assert_eq!(answer.header("content-length"), "100");
    assert_eq!(answer.header("accept-ranges"), "bytes");
}

#[tokio::test]
async fn a_range_that_goes_past_the_loaded_part_ends_where_the_part_ends() {
    let rig = rig().await;
    let download = unfinished(&rig).await;
    let answer = content(&rig, &download, Some("bytes=999950-2000000")).await;
    assert_eq!(answer.status, 206);
    assert_eq!(answer.bytes(), bytes(999_950, 1_000_000));
    assert_eq!(
        answer.header("content-range"),
        "bytes 999950-999999/10000000"
    );
}

#[tokio::test]
async fn an_open_range_and_no_range_give_everything_that_is_loaded_in_many_pieces() {
    let rig = rig().await;
    let download = unfinished(&rig).await;
    let open = content(&rig, &download, Some("bytes=999000-")).await;
    assert_eq!(
        (open.status.as_u16(), open.bytes()),
        (206, &bytes(999_000, 1_000_000)[..])
    );
    let all = content(&rig, &download, None).await;
    assert_eq!(all.status, 206);
    assert_eq!(all.bytes(), bytes(0, 1_000_000));
    assert_eq!(all.header("content-range"), "bytes 0-999999/10000000");
}

#[tokio::test]
async fn ac3_a_part_that_is_not_loaded_is_416_range_missing() {
    let rig = rig().await;
    let download = unfinished(&rig).await;
    for range in ["bytes=5000000-", "bytes=1000000-1000010", "bytes=-100"] {
        let answer = content(&rig, &download, Some(range)).await;
        answer.problem(416, "range.missing");
        assert_eq!(
            answer.header("content-range"),
            "bytes */10000000",
            "{range}"
        );
    }
}

#[tokio::test]
async fn a_header_that_is_not_understood_counts_as_no_header() {
    let rig = rig().await;
    let download = unfinished(&rig).await;
    for range in [
        "bytes=abc-",
        "items=0-5",
        "bytes=5-2",
        "bytes=-",
        "bytes=0-1,5-6",
        "bytes",
    ] {
        let answer = content(&rig, &download, Some(range)).await;
        assert_eq!(answer.status, 206, "{range}");
        assert_eq!(answer.bytes().len(), 1_000_000, "{range}");
    }
}

#[tokio::test]
async fn nothing_loaded_and_no_mark_is_416() {
    let rig = rig().await;
    let mut download = snapshot(3, State::Queued);
    download.name = "new.bin".into();
    rig.store.put(&download, None, None).await.expect("saved");
    content(&rig, &download, None)
        .await
        .problem(416, "range.missing");
}

#[tokio::test]
async fn a_download_of_unknown_size_says_so_with_a_star() {
    let rig = rig().await;
    let mut download = snapshot(4, State::Running);
    download.name = "live.bin".into();
    download.size = None;
    write(&rig.folder, "live.bin.dang-tai", &bytes(0, 300));
    let marked = mark(0, vec![piece(0, 300, 300)]);
    rig.store
        .put(&download, Some(&marked), None)
        .await
        .expect("saved");
    let answer = content(&rig, &download, Some("bytes=10-")).await;
    assert_eq!(answer.status, 206);
    assert_eq!(answer.header("content-range"), "bytes 10-299/*");
    assert_eq!(answer.bytes(), bytes(10, 300));
    let lost = content(&rig, &download, Some("bytes=300-")).await;
    lost.problem(416, "range.missing");
    assert_eq!(lost.header("content-range"), "");
    // A suffix needs the size.
    assert_eq!(
        content(&rig, &download, Some("bytes=-5"))
            .await
            .bytes()
            .len(),
        300
    );
}

#[tokio::test]
async fn a_finished_file_is_sent_whole_with_200_and_in_parts_with_206() {
    let rig = rig().await;
    let data = bytes(0, 5000);
    let download = finished(&rig, "done.bin", &data).await;
    let whole = content(&rig, &download, None).await;
    assert_eq!((whole.status.as_u16(), whole.bytes()), (200, &data[..]));
    assert_eq!(whole.header("content-range"), "");
    let part = content(&rig, &download, Some("bytes=4990-9999")).await;
    assert_eq!((part.status.as_u16(), part.bytes()), (206, &data[4990..]));
    let tail = content(&rig, &download, Some("bytes=-10")).await;
    assert_eq!(tail.bytes(), &data[4990..]);
    content(&rig, &download, Some("bytes=5000-"))
        .await
        .problem(416, "range.missing");
}

#[tokio::test]
async fn ac4_a_page_is_saved_by_the_browser_and_not_run() {
    let rig = rig().await;
    let download = finished(&rig, "evil.html", b"<script>alert(1)</script>").await;
    let answer = content(&rig, &download, None).await;
    assert_eq!(answer.status, 200);
    assert!(
        answer
            .header("content-disposition")
            .starts_with("attachment;")
    );
    assert_eq!(answer.header("x-content-type-options"), "nosniff");
    assert_eq!(answer.header("content-type"), "text/html");
}

#[tokio::test]
async fn audio_video_and_pictures_play_and_everything_else_is_saved() {
    let rig = rig().await;
    let cases = [
        ("a.mp4", "video/mp4", true),
        ("a.MP3", "audio/mpeg", true),
        ("a.png", "image/png", true),
        ("a.svg", "image/svg+xml", false),
        ("a.pdf", "application/pdf", false),
        ("a.exe", "application/octet-stream", false),
        ("noextension", "application/octet-stream", false),
    ];
    for (name, mime, plays) in cases {
        let download = finished(&rig, name, b"data").await;
        let answer = content(&rig, &download, None).await;
        assert_eq!(answer.header("content-type"), mime, "{name}");
        let saved = answer
            .header("content-disposition")
            .starts_with("attachment");
        assert_eq!(saved, !plays, "{name}");
        assert_eq!(
            answer.header("x-content-type-options") == "nosniff",
            !plays,
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_name_with_a_space_and_a_wide_letter_is_told_in_both_forms() {
    let rig = rig().await;
    let download = finished(&rig, "a b.txt", b"x").await;
    let line = content(&rig, &download, None).await;
    assert_eq!(
        line.header("content-disposition"),
        "attachment; filename=\"a_b.txt\"; filename*=UTF-8''a%20b.txt"
    );
    let wide = finished(&rig, "tệp.txt", b"x").await;
    let line = content(&rig, &wide, None).await;
    assert_eq!(
        line.header("content-disposition"),
        "attachment; filename=\"t_p.txt\"; filename*=UTF-8''t%E1%BB%87p.txt"
    );
}

#[tokio::test]
async fn an_unknown_download_a_missing_file_and_a_path_in_an_archive_are_404() {
    let rig = rig().await;
    let ghost = snapshot(9, State::Completed);
    let answer = content(&rig, &ghost, None).await;
    answer.problem(404, "download.missing");
    let mut gone = snapshot(5, State::Completed);
    gone.name = "gone.bin".into();
    rig.store.put(&gone, None, None).await.expect("saved");
    content(&rig, &gone, None)
        .await
        .problem(404, "file.missing");
    let real = finished(&rig, "real.bin", b"x").await;
    let uri = format!("/api/v1/downloads/{}/content?path=inner.txt", real.id);
    let inner = answer_raw(&rig.router, request(Method::GET, &uri, &[], None)).await;
    inner.problem(404, "file.missing");
}

#[tokio::test]
async fn a_file_that_is_shorter_than_the_mark_says_breaks_the_body() {
    let rig = rig().await;
    let mut download = snapshot(6, State::Running);
    download.name = "cut.bin".into();
    download.size = Some(1000);
    write(&rig.folder, "cut.bin.dang-tai", &bytes(0, 100));
    let marked = mark(1000, vec![piece(0, 1000, 500)]);
    rig.store
        .put(&download, Some(&marked), None)
        .await
        .expect("saved");
    let answer = content(&rig, &download, Some("bytes=0-499")).await;
    assert_eq!(answer.status, 206);
    assert!(answer.body.is_err());
}

#[tokio::test]
async fn a_download_without_a_folder_name_uses_the_default_folder_and_a_folder_below_it() {
    let rig = rig().await;
    let mut download = finished(&rig, "root.bin", b"abc").await;
    download.target.root = String::new();
    rig.store.put(&download, None, None).await.expect("saved");
    assert_eq!(content(&rig, &download, None).await.bytes(), b"abc");
    std::fs::create_dir(rig.folder.join("sub")).expect("folder");
    write(&rig.folder.join("sub"), "in.bin", b"xyz");
    download.name = "in.bin".into();
    download.target.folder = "sub".into();
    rig.store.put(&download, None, None).await.expect("saved");
    assert_eq!(content(&rig, &download, None).await.bytes(), b"xyz");
}

#[test]
fn available_is_the_part_from_the_start_that_exists() {
    let pieces = [
        piece(0, 100, 100),
        piece(100, 200, 50),
        piece(300, 400, 100),
    ];
    let (start, end) = (9, 3);
    let cases = [
        (0..40, Some(0..40)),
        (0..1000, Some(0..150)),
        (120..130, Some(120..130)),
        (140..1000, Some(140..150)),
        (150..160, None),
        (250..260, None),
        (300..350, Some(300..350)),
        (500..600, None),
        (5..5, None),
        (start..end, None),
    ];
    for (wanted, found) in cases {
        assert_eq!(available(&pieces, wanted.clone()), found, "{wanted:?}");
    }
    assert_eq!(available(&[], 0..10), None);
    assert_eq!(available(&[piece(0, 100, 0)], 0..10), None);
    assert_eq!(available(&[piece(u64::MAX - 1, u64::MAX, 5)], 0..9), None);
}
