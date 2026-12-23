//! The program as a user starts it.
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn command(home: &Path, extra: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xdownloader"));
    command.arg("--home").arg(home).args(extra);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    command
}

fn engine_file(home: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(home.join("engine.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn start(home: &Path, port: u16) -> Child {
    let child = command(home, &["--no-browser", "--port", &port.to_string()])
        .spawn()
        .unwrap();
    let begin = Instant::now();
    let mine = u64::from(child.id());
    while engine_file(home).is_none_or(|file| file["pid"] != mine) {
        assert!(begin.elapsed() < Duration::from_secs(20), "no engine.json");
        std::thread::sleep(Duration::from_millis(20));
    }
    child
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[cfg(unix)]
fn stop(child: &mut Child, signal: &str) -> Duration {
    let begin = Instant::now();
    let sent = Command::new("kill")
        .args([signal, &child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0));
    begin.elapsed()
}

#[cfg(not(unix))]
fn stop(child: &mut Child, _signal: &str) -> Duration {
    child.kill().unwrap();
    child.wait().unwrap();
    Duration::ZERO
}

#[test]
fn a_second_engine_ends_with_three_and_prints_the_port() {
    let home = tempfile::tempdir().unwrap();
    let port = port();
    let mut first = start(home.path(), port);
    let second = command(home.path(), &["--no-browser"]).output().unwrap();
    assert_eq!(second.status.code(), Some(3));
    assert!(
        text(&second).contains(&port.to_string()),
        "{}",
        text(&second)
    );
    stop(&mut first, "-TERM");
}

#[test]
fn a_second_engine_with_a_browser_ends_with_zero_and_names_the_address() {
    let home = tempfile::tempdir().unwrap();
    let port = port();
    let mut first = start(home.path(), port);
    let second = command(home.path(), &[]).output().unwrap();
    assert_eq!(second.status.code(), Some(0));
    assert!(text(&second).contains(&format!("http://127.0.0.1:{port}/")));
    stop(&mut first, "-TERM");
}

#[test]
fn a_stop_signal_ends_it_within_five_seconds_and_removes_engine_json() {
    for signal in ["-TERM", "-INT"] {
        let home = tempfile::tempdir().unwrap();
        let mut engine = start(home.path(), port());
        let took = stop(&mut engine, signal);
        assert!(took < Duration::from_secs(5), "{took:?}");
        if cfg!(unix) {
            assert!(engine_file(home.path()).is_none());
            assert!(home.path().join("logs/engine.log").is_file());
        }
    }
}

#[test]
fn after_a_kill_the_next_engine_starts() {
    let home = tempfile::tempdir().unwrap();
    let mut engine = start(home.path(), port());
    engine.kill().unwrap();
    engine.wait().unwrap();
    let mut again = start(home.path(), port());
    stop(&mut again, "-TERM");
}

#[test]
fn mistakes_end_with_two_and_other_failures_with_one() {
    let home = tempfile::tempdir().unwrap();
    let wrong = Command::new(env!("CARGO_BIN_EXE_xdownloader"))
        .arg("--what")
        .output()
        .unwrap();
    assert_eq!(wrong.status.code(), Some(2));
    assert!(text(&wrong).contains("usage: xdownloader"));
    std::fs::write(home.path().join("engine.db"), "not a database, only text").unwrap();
    let broken = command(home.path(), &["--no-browser"]).output().unwrap();
    assert_eq!(broken.status.code(), Some(1));
    assert!(text(&broken).contains("store."), "{}", text(&broken));
}

#[test]
fn the_home_folder_can_come_from_the_environment() {
    let home = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_xdownloader"));
    command
        .env("XDOWNLOADER_HOME", home.path())
        .args(["--no-browser", "--port", &port().to_string()])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut engine = command.spawn().unwrap();
    while engine_file(home.path()).is_none() {
        std::thread::sleep(Duration::from_millis(20));
    }
    stop(&mut engine, "-TERM");
}
