//! People sign in on the real engine: a name and a password, or a start code, buy a session.
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;
use xd_core::control::{Secret, Stop};
use xd_platform_os::Call;
use xd_platform_os::fake::FakeOs;
use xd_runtime::http::Listen;
use xd_runtime::{Computer, EngineFile, Options, StartError, serve};

const LIST: &str = "/api/v1/downloads";

/// The engine opens the Web UI, so it makes a start code.
fn browsing(dir: &tempfile::TempDir) -> Options {
    Options {
        rule_keys: Vec::new(),
        home: dir.path().to_path_buf(),
        port: 0,
        open_browser: true,
        web_dir: None,
        listen: Some(Listen {
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
            allow_remote: false,
        }),
    }
}

fn computer(dir: &tempfile::TempDir, os: &Arc<FakeOs>) -> Computer {
    Computer {
        os: os.clone(),
        folder: dir.path().join("downloads"),
    }
}

struct Engine {
    dir: tempfile::TempDir,
    port: u16,
    os: Arc<FakeOs>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<(), StartError>>,
}

impl Engine {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let os = Arc::new(FakeOs::default());
        let (stop, rx) = watch::channel(false);
        let computer = computer(&dir, &os);
        let mut task = tokio::spawn(serve(browsing(&dir), Stop(rx), vec![], computer));
        let port = loop {
            if let Some(file) = EngineFile::read(dir.path())
                && file.port > 0
            {
                break file.port;
            }
            tokio::select! {
                result = &mut task => panic!("the engine ended before readiness: {result:?}"),
                () = tokio::time::sleep(Duration::from_millis(10)) => {}
            }
        };
        Self {
            dir,
            port,
            os,
            stop,
            task,
        }
    }

    async fn end(self) {
        self.stop.send(true).unwrap();
        self.task.await.unwrap().unwrap();
    }

    /// A user of the engine, stored as the future user screens will store one.
    fn user(&self, name: &str, password: &str, role: &str) {
        let hash = xd_feature_access::hash(&Secret(password.to_owned())).unwrap();
        let db = rusqlite::Connection::open(self.dir.path().join("engine.db")).unwrap();
        db.execute(
            "INSERT INTO access_user(id, name, password_hash, role) VALUES (?1, ?1, ?2, ?3)",
            rusqlite::params![name, hash, role],
        )
        .unwrap();
    }

    /// One request on its own connection: the status, the head and the body as text.
    async fn call(&self, method: &str, path: &str, lines: &[&str], body: &str) -> Reply {
        let mut socket = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        let head: String = lines.iter().map(|line| format!("{line}\r\n")).collect();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{head}\r\n{body}",
            self.port,
            body.len()
        );
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut text = String::new();
        socket.read_to_string(&mut text).await.unwrap();
        Reply(text)
    }

    async fn sign_in(&self, name: &str, password: &str) -> Reply {
        let body = format!(r#"{{"user":"{name}","password":"{password}"}}"#);
        self.call("POST", "/api/v1/sessions", &[], &body).await
    }

    async fn get(&self, path: &str, cookie: &str) -> Reply {
        self.call("GET", path, &[&format!("Cookie: {cookie}")], "")
            .await
    }

    /// The start code of the address that the engine opened in the browser.
    fn start_code(&self) -> String {
        let calls = self.os.calls.lock().unwrap().clone();
        let Some(Call::Open(address)) = calls.into_iter().next() else {
            panic!("the engine opened nothing");
        };
        let address = address.to_string_lossy().into_owned();
        address.split("code=").nth(1).unwrap().to_owned()
    }

    async fn start_with(&self, code: &str) -> Reply {
        let body = format!(r#"{{"start_code":"{code}"}}"#);
        self.call("POST", "/api/v1/sessions", &[], &body).await
    }
}

struct Reply(String);

impl Reply {
    fn status(&self) -> &str {
        self.0.split(' ').nth(1).unwrap()
    }

    /// `name=value` of the cookie that the answer sets.
    fn cookie(&self) -> String {
        let line = self.0.lines().find_map(|l| l.strip_prefix("set-cookie: "));
        line.unwrap().split(';').next().unwrap().to_owned()
    }

    fn sets(&self) -> &str {
        let line = self.0.lines().find(|l| l.starts_with("set-cookie: "));
        line.unwrap()
    }
}

fn home_of(engine: &Engine) -> &Path {
    engine.dir.path()
}

// AC1
#[tokio::test]
async fn a_person_who_signs_in_reads_the_downloads_with_the_cookie() {
    let engine = Engine::start().await;
    engine.user("ann", "correct horse battery", "viewer");
    let wrong = engine.sign_in("ann", "wrong horse battery").await;
    assert_eq!(wrong.status(), "401", "{}", wrong.0);
    let reply = engine.sign_in("ann", "correct horse battery").await;
    assert_eq!(reply.status(), "201", "{}", reply.0);
    assert!(!reply.sets().contains("Secure"), "{}", reply.0);
    let cookie = reply.cookie();
    assert!(engine.get(LIST, &cookie).await.status() == "200");
    assert!(home_of(&engine).join("engine.db").is_file());
    engine.end().await;
}

// AC2
#[tokio::test]
async fn a_cookie_of_a_signed_out_session_is_refused() {
    let engine = Engine::start().await;
    engine.user("ann", "correct horse battery", "member");
    let cookie = engine
        .sign_in("ann", "correct horse battery")
        .await
        .cookie();
    let origin = "Origin: http://127.0.0.1";
    let host_origin = format!("{origin}:{}", engine.port);
    let out = engine
        .call(
            "DELETE",
            "/api/v1/sessions/current",
            &[&format!("Cookie: {cookie}"), &host_origin],
            "",
        )
        .await;
    assert_eq!(out.status(), "204", "{}", out.0);
    let again = engine.get(LIST, &cookie).await;
    assert_eq!(again.status(), "401", "{}", again.0);
    engine.end().await;
}

// AC3
#[tokio::test]
async fn a_start_code_of_the_engine_signs_in_once() {
    let engine = Engine::start().await;
    let code = engine.start_code();
    let first = engine.start_with(&code).await;
    assert_eq!(first.status(), "201", "{}", first.0);
    assert_eq!(engine.get(LIST, &first.cookie()).await.status(), "200");
    let second = engine.start_with(&code).await;
    assert_eq!(second.status(), "401", "{}", second.0);
    assert!(second.0.contains("session.refused"), "{}", second.0);
    engine.end().await;
}

// AC3
#[tokio::test]
async fn a_start_code_that_is_older_than_thirty_seconds_is_refused() {
    let engine = Engine::start().await;
    let code = engine.start_code();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    let late = engine.start_with(&code).await;
    assert_eq!(late.status(), "401", "{}", late.0);
    tokio::time::resume();
    let again = engine.start_with(&code).await;
    assert_eq!(again.status(), "401", "{}", again.0);
    engine.end().await;
}

#[tokio::test]
async fn a_made_up_cookie_and_a_foreign_page_get_nothing() {
    let engine = Engine::start().await;
    let made_up = format!("xdl_session={}", "0".repeat(64));
    assert_eq!(engine.get(LIST, &made_up).await.status(), "401");
    assert_eq!(engine.call("GET", LIST, &[], "").await.status(), "401");
    let evil = ["Origin: https://evil.com"];
    let body = r#"{"user":"ann","password":"x"}"#;
    let foreign = engine.call("POST", "/api/v1/sessions", &evil, body).await;
    assert_eq!(foreign.status(), "403", "{}", foreign.0);
    engine.end().await;
}
