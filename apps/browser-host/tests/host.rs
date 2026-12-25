//! The host as the browser runs it: a program with messages on stdin and stdout, and an engine
//! (examples/host-fake-engine.rs) that it starts when it does not run.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tempfile::TempDir;

/// The stand-in for the engine program. A run that builds only the tests (as the coverage run
/// does) does not build the examples, so it is built here when it is missing.
fn fake_engine() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let bin = PathBuf::from(env!("CARGO_BIN_EXE_xdownloader-host"));
        let profile = bin.parent().unwrap();
        let name = format!("host-fake-engine{}", std::env::consts::EXE_SUFFIX);
        let program = profile.join("examples").join(name);
        if !program.is_file() {
            let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
            let mut build = Command::new(std::env::var_os("CARGO").unwrap());
            build.args(["build", "--example", "host-fake-engine", "--manifest-path"]);
            build
                .arg(manifest)
                .arg("--target-dir")
                .arg(profile.parent().unwrap());
            if profile.ends_with("release") {
                build.arg("--release");
            }
            assert!(build.status().unwrap().success());
        }
        program
    })
    .clone()
}

fn engine_port(home: &Path) -> Option<u16> {
    let text = std::fs::read_to_string(home.join("engine.json")).ok()?;
    let file: Value = serde_json::from_str(&text).ok()?;
    u16::try_from(file["port"].as_u64()?).ok()
}

/// A home folder; the engine that runs in it is told to stop when the test ends.
struct Home(TempDir);

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::write(self.0.path().join("stop"), "");
        let begin = Instant::now();
        while engine_port(self.0.path()).is_some() && begin.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// A running host and the way to talk to it.
struct Host {
    child: Child,
}

impl Host {
    fn start(home: &Path, engine: &Path) -> Self {
        let child = Command::new(env!("CARGO_BIN_EXE_xdownloader-host"))
            .arg("chrome-extension://abcdefghijklmnopabcdefghijklmnop/")
            .env("XDOWNLOADER_HOME", home)
            .env("XDL_ENGINE", engine)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        Self { child }
    }

    fn send_raw(&mut self, bytes: &[u8]) {
        let stdin = self.child.stdin.as_mut().unwrap();
        stdin
            .write_all(&u32::try_from(bytes.len()).unwrap().to_ne_bytes())
            .unwrap();
        stdin.write_all(bytes).unwrap();
        stdin.flush().unwrap();
    }

    fn send(&mut self, message: &Value) {
        self.send_raw(message.to_string().as_bytes());
    }

    fn receive(&mut self) -> Option<Value> {
        let out = self.child.stdout.as_mut().unwrap();
        let mut head = [0_u8; 4];
        out.read_exact(&mut head).ok()?;
        let mut body = vec![0_u8; u32::from_ne_bytes(head) as usize];
        out.read_exact(&mut body).ok()?;
        serde_json::from_slice(&body).ok()
    }

    fn hello(&mut self) -> Value {
        self.send(&json!({"type": "hello", "version": 1}));
        self.receive().unwrap()
    }

    fn call(&mut self, id: u64, method: &str, path: &str, body: &Value) -> Value {
        self.send(&json!({"type": "call", "id": id, "method": method, "path": path, "body": body}));
        self.receive().unwrap()
    }

    /// Closes stdin as the browser does, and waits for the end.
    fn close(mut self) -> std::process::ExitStatus {
        drop(self.child.stdin.take());
        self.child.wait().unwrap()
    }
}

fn silent() -> (Home, PathBuf) {
    (Home(TempDir::new().unwrap()), fake_engine())
}

#[test]
fn test_ac1_a_stopped_engine_is_started_and_has_the_download() {
    let (home, engine) = silent();
    let mut host = Host::start(home.0.path(), &engine);
    let hello = host.hello();
    assert_eq!(hello, json!({"type": "hello", "version": 1, "engine": ""}));
    let begin = Instant::now();
    let reply = host.call(
        1,
        "POST",
        "/downloads",
        &json!({"url": "https://example.test/a.zip"}),
    );
    assert!(begin.elapsed() < Duration::from_secs(10));
    assert_eq!(reply["type"], "reply");
    assert_eq!(reply["status"], 200);
    assert_eq!(reply["body"]["body"]["url"], "https://example.test/a.zip");
    assert_eq!(reply["body"]["route"], "/downloads");
    assert!(engine_port(home.0.path()).is_some());
    assert!(host.close().success());
    assert!(
        engine_port(home.0.path()).is_some(),
        "the engine outlives the host"
    );
}

#[test]
fn test_ac1_a_missing_program_fails_with_one_message_and_nothing_else() {
    let home = Home(TempDir::new().unwrap());
    let mut host = Host::start(home.0.path(), &home.0.path().join("no-such-engine"));
    host.hello();
    let reply = host.call(5, "GET", "/health", &Value::Null);
    assert_eq!(
        reply,
        json!({"type": "fail", "id": 5, "code": "engine.not_started"})
    );
    assert!(host.close().success());
}

#[test]
fn test_ac2_a_running_engine_answers_within_100_ms() {
    let (home, engine) = silent();
    let mut host = Host::start(home.0.path(), &engine);
    host.hello();
    assert_eq!(host.call(0, "GET", "/health", &Value::Null)["status"], 200);
    let mut times = Vec::new();
    for id in 1..=100 {
        let begin = Instant::now();
        let reply = host.call(id, "GET", "/health", &Value::Null);
        times.push(begin.elapsed());
        assert_eq!(
            (reply["id"].as_u64(), reply["status"].as_u64()),
            (Some(id), Some(200))
        );
    }
    times.truncate(95);
    assert!(
        times.iter().max().unwrap() < &Duration::from_millis(100),
        "{times:?}"
    );
    host.close();
}

#[test]
fn the_key_never_reaches_the_browser_and_the_browser_cannot_choose_it() {
    let (home, engine) = silent();
    let mut host = Host::start(home.0.path(), &engine);
    host.hello();
    host.send(
        &json!({"type": "call", "id": 1, "method": "GET", "path": "/api/v1/echo",
        "headers": [["Authorization", "Bearer bad"], ["X-Test", "kept"], ["Host", "evil"]]}),
    );
    let reply = host.receive().unwrap();
    assert_eq!(reply["status"], 200, "the host sets the key itself");
    assert_eq!(reply["body"]["x_test"], "kept");
    assert_eq!(
        reply["body"]["route"], "/echo",
        "a path below /api/v1 is not prefixed twice"
    );
    let key = std::fs::read_to_string(home.0.path().join("engine.key")).unwrap();
    assert!(!reply.to_string().contains(key.trim()));
    host.close();
}

#[test]
fn an_empty_answer_has_a_null_body_and_a_big_one_is_a_failure() {
    let (home, engine) = silent();
    let mut host = Host::start(home.0.path(), &engine);
    host.hello();
    let empty = host.call(1, "DELETE", "/empty", &Value::Null);
    assert_eq!(
        (empty["status"].as_u64(), &empty["body"]),
        (Some(204), &Value::Null)
    );
    let big = host.call(2, "GET", "/big", &Value::Null);
    assert_eq!(
        big,
        json!({"type": "fail", "id": 2, "code": "host.too_big"})
    );
    host.close();
}

#[test]
fn another_version_is_refused_and_the_host_ends() {
    let (home, engine) = silent();
    let mut host = Host::start(home.0.path(), &engine);
    host.send(&json!({"type": "hello", "version": 2}));
    assert_eq!(
        host.receive().unwrap(),
        json!({"type": "fail", "id": 0, "code": "host.version"})
    );
    assert!(host.close().success());
    let mut first_is_a_call = Host::start(home.0.path(), &engine);
    first_is_a_call.send(&json!({"type": "listen", "kinds": []}));
    assert_eq!(first_is_a_call.receive().unwrap()["code"], "host.version");
    first_is_a_call.close();
}

#[test]
fn a_message_that_cannot_be_read_gets_a_failure_and_the_session_goes_on() {
    let (home, engine) = silent();
    let mut host = Host::start(home.0.path(), &engine);
    host.hello();
    host.send_raw(b"not json");
    assert_eq!(host.receive().unwrap()["code"], "host.bad_message");
    assert_eq!(
        host.hello()["code"],
        "host.bad_message",
        "a second Hello is no call"
    );
    let bad_method = host.call(3, "G ET", "/health", &Value::Null);
    assert_eq!(
        bad_method,
        json!({"type": "fail", "id": 3, "code": "host.bad_message"})
    );
    host.send(
        &json!({"type": "call", "id": 4, "method": "GET", "path": "/health",
        "headers": [["bad name", "x"]]}),
    );
    assert_eq!(
        host.receive().unwrap(),
        json!({"type": "fail", "id": 4, "code": "host.bad_message"})
    );
    assert_eq!(host.call(5, "GET", "/health", &Value::Null)["status"], 200);
    host.close();
}

#[test]
fn events_are_passed_on_and_do_not_start_the_engine() {
    let (home, engine) = silent();
    let mut host = Host::start(home.0.path(), &engine);
    host.hello();
    host.send(&json!({"type": "listen", "kinds": []}));
    assert_eq!(
        host.receive().unwrap(),
        json!({"type": "fail", "id": 0, "code": "engine.not_started"})
    );
    assert!(engine_port(home.0.path()).is_none());
    assert_eq!(host.call(1, "GET", "/health", &Value::Null)["status"], 200);
    host.send(&json!({"type": "listen", "kinds": ["download.added"]}));
    let first = host.receive().unwrap();
    assert_eq!(first["event"]["kinds"], "kinds=download%2Eadded");
    assert_eq!(
        host.receive().unwrap(),
        json!({"type": "event", "event": {"n": 2}})
    );
    host.send(&json!({"type": "listen", "kinds": []}));
    assert_eq!(host.receive().unwrap()["event"]["kinds"], "");
    host.close();
}

#[test]
fn a_message_above_the_limit_ends_the_host_with_an_error() {
    let (home, engine) = silent();
    let mut host = Host::start(home.0.path(), &engine);
    host.hello();
    let stdin = host.child.stdin.as_mut().unwrap();
    stdin.write_all(&65_000_000_u32.to_ne_bytes()).unwrap();
    stdin.flush().unwrap();
    assert!(!host.child.wait().unwrap().success());
}

// On Windows `register` writes the registry of the user: it is not run by a test there.
#[cfg(not(windows))]
#[test]
fn register_writes_the_manifests_and_refuses_a_bad_id() {
    let home = TempDir::new().unwrap();
    let id = "abcdefghijklmnopabcdefghijklmnop";
    let run = |words: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_xdownloader-host"));
        command
            .env("XDOWNLOADER_HOME", home.path().join("engine"))
            .env("HOME", home.path());
        command.env("USERPROFILE", home.path()).args(words);
        command.stdin(Stdio::null()).output().unwrap()
    };
    let done = run(&["register", id]);
    assert!(done.status.success());
    let shown = String::from_utf8(done.stdout).unwrap();
    assert!(
        shown.contains("com.jooservices.xdownloader.json") || shown.contains("native-messaging")
    );
    assert!(!shown.contains("snap/"));
    assert!(!shown.contains(".var/"));
    assert!(!home.path().join("snap").exists());
    assert!(!home.path().join(".var").exists());
    assert!(!shown.contains('\\'));
    assert!(!run(&["register", "bad"]).status.success());
}
