//! The icon as a user uses it.
#[path = "support/engine_cleanup.rs"]
mod engine_cleanup;
mod support;

use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use engine_cleanup::EngineCleanup;
use support::ChildGuard;

fn icon(home: &Path) -> ChildGuard {
    ChildGuard::new(
        Command::new(env!("CARGO_BIN_EXE_xdownloader-icon"))
            .env("XDOWNLOADER_HOME", home)
            .arg("--no-browser")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}

fn engine_file(home: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(home.join("engine.json")).ok()?;
    serde_json::from_str(&text).ok()
}

/// Ends the engine that the icon started, and waits until it let go of the folder.
fn end(home: &Path) {
    let pid = engine_file(home).unwrap()["pid"].to_string();
    let (program, args) = if cfg!(windows) {
        ("taskkill", vec!["/PID", &pid, "/F"])
    } else {
        ("kill", vec!["-TERM", &pid])
    };
    Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    while xd_runtime::preflight(home).is_err() {
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_icon_used_twice_at_once_leaves_one_engine_that_answers() {
    let home = tempfile::tempdir().unwrap();
    let _cleanup = EngineCleanup::new(home.path());
    let (mut first, mut second) = (icon(home.path()), icon(home.path()));
    assert!(first.wait().unwrap().success());
    assert!(second.wait().unwrap().success());
    let file = engine_file(home.path()).unwrap();
    let port = u16::try_from(file["port"].as_u64().unwrap()).unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_ok());
    let mut third = icon(home.path());
    assert!(third.wait().unwrap().success());
    assert_eq!(engine_file(home.path()).unwrap(), file);
    end(home.path());
}

#[test]
fn an_engine_that_cannot_start_shows_failed_html_with_the_code_and_the_log() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(home.path().join("engine.db"), "not a database, only text").unwrap();
    let mut icon = icon(home.path());
    let status = icon.wait().unwrap();
    assert_eq!(status.code(), Some(1));
    let page = std::fs::read_to_string(home.path().join("failed.html")).unwrap();
    assert!(page.contains("store.damaged"), "{page}");
    let log = home.path().join("logs/engine.log");
    let shown = log.to_string_lossy().replace('\\', "/");
    assert!(page.contains(&shown), "{page}");
    assert!(engine_file(home.path()).is_none());
}

#[test]
fn the_icon_without_options_opens_the_engine_that_runs() {
    let home = tempfile::tempdir().unwrap();
    let _lock = xd_runtime::acquire(home.path()).unwrap();
    let file = r#"{"port":17487,"pid":1,"version":"1"}"#;
    std::fs::write(home.path().join("engine.json"), file).unwrap();
    let status = Command::new(env!("CARGO_BIN_EXE_xdownloader-icon"))
        .env("XDOWNLOADER_HOME", home.path())
        .status()
        .unwrap();
    assert!(status.success());
}
