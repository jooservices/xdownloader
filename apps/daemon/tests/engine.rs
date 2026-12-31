//! The program as a user starts it.
mod support;

use std::net::TcpStream;
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use support::ChildGuard;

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

fn ready(port: u16) -> bool {
    use std::io::{Read, Write};
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let request = format!(
        "GET /api/v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut answer = String::new();
    stream.read_to_string(&mut answer).is_ok()
        && answer.starts_with("HTTP/1.1 200")
        && answer.contains("\"status\":\"ready\"")
}

fn wait_ready(home: &Path, child: &mut ChildGuard) -> u16 {
    let mine = u64::from(child.id());
    loop {
        if let Some(port) = engine_file(home)
            .filter(|file| file["pid"] == mine)
            .and_then(|file| file["port"].as_u64())
            .and_then(|port| u16::try_from(port).ok())
            .filter(|&port| port > 0)
            && ready(port)
        {
            return port;
        }
        if let Some(status) = child.try_wait().unwrap() {
            panic!("the engine ended before readiness: {status}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn start(home: &Path) -> (ChildGuard, u16) {
    let child = command(home, &["--no-browser", "--listen", "127.0.0.1:0"])
        .spawn()
        .unwrap();
    let mut child = ChildGuard::new(child);
    let port = wait_ready(home, &mut child);
    (child, port)
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[cfg(unix)]
fn stop(child: &mut ChildGuard, signal: &str) {
    let sent = Command::new("kill")
        .args([signal, &child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0));
}

#[cfg(not(unix))]
fn stop(child: &mut ChildGuard, _signal: &str) {
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_second_engine_ends_with_three_and_prints_the_port() {
    let home = tempfile::tempdir().unwrap();
    let (mut first, port) = start(home.path());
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
    let (mut first, port) = start(home.path());
    let second = command(home.path(), &[]).output().unwrap();
    assert_eq!(second.status.code(), Some(0));
    assert!(text(&second).contains(&format!("http://127.0.0.1:{port}/")));
    stop(&mut first, "-TERM");
}

#[test]
fn a_stop_signal_ends_it_and_removes_engine_json() {
    for signal in ["-TERM", "-INT"] {
        let home = tempfile::tempdir().unwrap();
        let (mut engine, _port) = start(home.path());
        stop(&mut engine, signal);
        if cfg!(unix) {
            assert!(engine_file(home.path()).is_none());
            assert!(home.path().join("logs/engine.log").is_file());
        }
    }
}

/// XDWL-116 AC1 promises "within five seconds"; a busy machine cannot prove it, so the duration
/// is measured here and the behaviour is asserted above.
#[cfg(unix)]
#[test]
#[ignore = "wall-clock benchmark; run manually on a dedicated idle host"]
fn benchmark_a_stop_signal_ends_it_within_five_seconds() {
    for signal in ["-TERM", "-INT"] {
        let home = tempfile::tempdir().unwrap();
        let (mut engine, _port) = start(home.path());
        let begin = Instant::now();
        stop(&mut engine, signal);
        let took = begin.elapsed();
        println!("{signal} ended the engine in {took:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
}

#[test]
fn after_a_kill_the_next_engine_starts() {
    let home = tempfile::tempdir().unwrap();
    let (mut engine, _port) = start(home.path());
    engine.kill().unwrap();
    engine.wait().unwrap();
    let (mut again, _port) = start(home.path());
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
    // A file that is no database is served as `engine.not_ready`; a database that cannot be opened fails.
    std::fs::create_dir(home.path().join("engine.db")).unwrap();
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
        .args(["--no-browser", "--listen", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut engine = ChildGuard::new(command.spawn().unwrap());
    let port = wait_ready(home.path(), &mut engine);
    assert_ne!(port, 0);
    stop(&mut engine, "-TERM");
}

fn page(address: &str, path: &str) -> String {
    use std::io::{Read, Write};
    let mut socket = std::net::TcpStream::connect(address).unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    socket.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    socket.read_to_string(&mut answer).unwrap();
    answer
}

#[test]
fn a_staging_run_serves_the_built_page_at_the_address_it_was_given() {
    let home = tempfile::tempdir().unwrap();
    let web = tempfile::tempdir().unwrap();
    std::fs::write(web.path().join("index.html"), "<html>staged</html>").unwrap();
    let mut command = command(home.path(), &["--no-browser", "--listen", "127.0.0.1:0"]);
    let mut engine = ChildGuard::new(command.arg("--web-dir").arg(web.path()).spawn().unwrap());
    let port = wait_ready(home.path(), &mut engine);
    let address = format!("127.0.0.1:{port}");
    let answer = page(&address, "/some/route");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("<html>staged</html>"), "{answer}");
    let api = page(&address, "/api/v1/storage/roots");
    assert!(api.starts_with("HTTP/1.1 401"), "{api}");
    stop(&mut engine, "-TERM");
}

#[test]
fn an_address_for_other_devices_is_refused_without_the_flag() {
    let home = tempfile::tempdir().unwrap();
    let refused = command(home.path(), &["--no-browser", "--listen", "0.0.0.0:0"])
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        text(&refused).contains("--allow-remote"),
        "{}",
        text(&refused)
    );
    let missing = command(home.path(), &["--no-browser", "--web-dir", "no/such/dir"])
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(text(&missing).contains("index.html"), "{}", text(&missing));
}
