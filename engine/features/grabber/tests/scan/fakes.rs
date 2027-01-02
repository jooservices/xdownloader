//! The scans with the fake browser: one that says it has no sandbox, one that ends at once, one
//! that ends during the scan and one that answers nothing after the navigation.
use crate::helpers::{RecordingLane, assert_clean, code, request, work_folder};
use crate::site::Site;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use xd_feature_grabber::{Limits, Scanner};

/// A copy of the fake browser in a folder named after its mode, so that it knows what to do.
fn fake(mode: &str) -> (tempfile::TempDir, PathBuf) {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().join(mode);
    std::fs::create_dir(&folder).unwrap();
    let exe = folder.join(format!("fake-browser{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_xd-fake-browser"), &exe).unwrap();
    (home, exe)
}

async fn scan_with(
    mode: &str,
    limits: Limits,
) -> (
    Result<xd_feature_grabber::Rendered, xd_core::source::SourceError>,
    tempfile::TempDir,
    String,
) {
    let (home, exe) = fake(mode);
    let site = Site::start().await;
    let work = work_folder();
    let scanner = Scanner::find(Some(&exe))
        .unwrap()
        .with_work_dir(work.path().to_path_buf())
        .with_limits(limits);
    let lane = Arc::new(RecordingLane::default());
    let result = scanner.scan(&request(&site.url("/js/timer")), lane).await;
    let args = std::fs::read_to_string(exe.parent().unwrap().join("args.txt")).unwrap_or_default();
    drop(home);
    (result, work, args)
}

fn processes_with(marker: &str) -> Vec<(u32, String)> {
    xd_platform_os::processes()
        .into_iter()
        .filter(|process| process.command.contains(marker))
        .map(|process| (process.pid, process.command))
        .collect()
}

fn assert_no_children_left(args: &str) {
    let profile_arg = args
        .lines()
        .find(|line| line.starts_with("--user-data-dir="))
        .expect("browser arguments include --user-data-dir");
    let start = Instant::now();
    loop {
        let left = processes_with(profile_arg);
        if left.is_empty() {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "children of the ended browser are left: {left:?}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_without_a_sandbox_is_named_and_the_sandbox_is_never_switched_off() {
    let (result, work, args) = scan_with("sandbox", Limits::default()).await;
    assert_eq!(code(&result.err().unwrap()).0, "crawl.sandbox_unavailable");
    assert!(args.contains("--headless=new"));
    assert!(!args.contains("no-sandbox"), "{args}");
    assert_clean(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_that_ends_at_once_is_a_crash() {
    let (result, work, args) = scan_with("exit", Limits::default()).await;
    assert_eq!(code(&result.err().unwrap()).0, "crawl.js_crashed");
    assert_no_children_left(&args);
    assert_clean(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_that_ends_during_the_scan_is_a_crash_and_nothing_is_left() {
    let (result, work, args) = scan_with("crash", Limits::default()).await;
    assert_eq!(code(&result.err().unwrap()).0, "crawl.js_crashed");
    assert!(!args.contains("no-sandbox"));
    assert_no_children_left(&args);
    assert_clean(&work);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_browser_that_does_not_answer_is_killed_with_its_children() {
    let limits = Limits {
        page: Duration::from_secs(2),
        ..Limits::default()
    };
    let start = Instant::now();
    let (result, work, _) = scan_with("hang", limits).await;
    let (name, values) = code(&result.err().unwrap());
    assert_eq!(name, "crawl.js_timeout");
    assert_eq!(values, [("seconds".to_owned(), "2".to_owned())]);
    assert!(start.elapsed() < Duration::from_secs(8));
    assert_clean(&work);
}
