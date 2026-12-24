//! The real way a program is started: directly, with a time limit, and stopped on request.
use std::{ffi::OsString, path::PathBuf, time::Duration};
use tokio::sync::watch;
use xd_core::control::Stop;
use xd_step_scan::run::{LONGEST, RunError, Runner, SystemRunner};

fn fake() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_xd-fake-scanner"))
}

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

fn idle() -> (watch::Sender<bool>, Stop) {
    let (tx, rx) = watch::channel(false);
    (tx, Stop(rx))
}

#[tokio::test]
async fn the_longest_time_is_ten_minutes() {
    assert_eq!(LONGEST, Duration::from_secs(600));
}

#[tokio::test]
async fn returns_the_text_and_the_code() {
    let (_tx, stop) = idle();
    let out = SystemRunner::default()
        .run(&fake(), &args(&["say", "hello", "7"]), stop)
        .await
        .unwrap();
    // The line ending is `\n` or `\r\n` by system.
    assert_eq!(out.stdout.trim_end(), "hello");
    assert_eq!(out.code, Some(7));
}

#[tokio::test]
async fn a_program_that_does_not_exist_is_missing() {
    let (_tx, stop) = idle();
    let nothing = std::env::temp_dir().join("xd-step-scan-no-such-program");
    let out = SystemRunner::default().run(&nothing, &[], stop).await;
    assert_eq!(out, Err(RunError::Missing));
}

#[tokio::test]
async fn a_file_that_is_no_program_is_failed() {
    let (_tx, stop) = idle();
    let dir = std::env::temp_dir().join("xd-step-scan-run-test");
    std::fs::create_dir_all(&dir).unwrap();
    let text = dir.join("not-a-program.txt");
    std::fs::write(&text, "just text\n").unwrap();
    let out = SystemRunner::default().run(&text, &[], stop).await;
    assert_eq!(out, Err(RunError::Failed));
}

#[tokio::test]
async fn a_program_that_takes_too_long_is_ended() {
    let (_tx, stop) = idle();
    let out = SystemRunner::new(Duration::from_millis(200))
        .run(&fake(), &args(&["sleep"]), stop)
        .await;
    assert_eq!(out, Err(RunError::Timeout));
}

#[tokio::test]
async fn a_stop_ends_the_program() {
    let (tx, stop) = idle();
    tx.send(true).unwrap();
    let out = SystemRunner::default()
        .run(&fake(), &args(&["sleep"]), stop)
        .await;
    assert_eq!(out, Err(RunError::Stopped));
}
