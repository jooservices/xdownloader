//! AC1 against the real engine binary.
//!
//! The first test sends the old unquoted `If-Match` (revision 1 goes out as `If-Match: 1`) and
//! proves the engine answers 428 `revision.missing`. The second sends the quoted revision the
//! web helper builds and proves the note and tags changes are saved.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::Request;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};

struct Engine {
    port: u16,
    key: String,
    home: tempfile::TempDir,
    child: Child,
}

struct Call<'a> {
    method: &'a str,
    path: &'a str,
    /// `None` omits the header. A present value is sent exactly, with no extra quotes.
    if_match: Option<&'a str>,
    body: &'a str,
}

impl Engine {
    async fn start() -> Self {
        let home = tempfile::tempdir().expect("a home folder");
        let user = home.path().join("user");
        std::fs::create_dir_all(user.join("Downloads")).expect("a download folder");
        let chosen = free_port().await.to_string();
        let mut command = Command::new(engine_program());
        command
            .args(["--no-browser", "--port", &chosen, "--home"])
            .arg(home.path())
            .env("XDOWNLOADER_HOME", home.path())
            .env("HOME", &user)
            .env("USERPROFILE", &user)
            .env("XDG_DOWNLOAD_DIR", user.join("Downloads"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command.spawn().expect("start the engine");
        let pid = child.id().expect("a process id");
        let (port, key) = ready(home.path(), pid, &mut child).await;
        Self {
            port,
            key,
            home,
            child,
        }
    }

    async fn create(&self) -> Value {
        let body =
            json!({ "url": "http://127.0.0.1:9/a.bin", "desired_state": "paused" }).to_string();
        let (status, value) = self
            .exchange(Call {
                method: "POST",
                path: "/api/v1/downloads",
                if_match: None,
                body: &body,
            })
            .await;
        assert_eq!(status, 201, "{value}");
        assert!(self.home.path().join("engine.key").is_file());
        value
    }

    async fn patch(&self, download: &Value, if_match: &str, body: &str) -> (u16, Value) {
        let id = download["id"].as_str().expect("an id");
        let path = format!("/api/v1/downloads/{id}");
        self.exchange(Call {
            method: "PATCH",
            path: &path,
            if_match: Some(if_match),
            body,
        })
        .await
    }

    async fn exchange(&self, call: Call<'_>) -> (u16, Value) {
        let stream = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .expect("connect");
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .expect("http");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let request = request(self.port, &self.key, &call);
        let response = sender.send_request(request).await.expect("send");
        let status = response.status().as_u16();
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("body")
            .to_bytes();
        let value =
            serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({ "raw": bytes_text(&bytes) }));
        (status, value)
    }

    async fn stop(mut self) {
        self.child.kill().await.expect("stop the engine");
    }
}

fn request(port: u16, key: &str, call: &Call<'_>) -> Request<Full<Bytes>> {
    let mut builder = Request::builder()
        .method(call.method)
        .uri(call.path)
        .header("host", format!("127.0.0.1:{port}"))
        .header("authorization", format!("Bearer {key}"))
        .header("content-type", "application/json");
    if let Some(value) = call.if_match {
        builder = builder.header("if-match", value);
    }
    builder
        .body(Full::new(Bytes::from(call.body.to_owned())))
        .expect("a request")
}

fn bytes_text(bytes: &Bytes) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

async fn ready(home: &Path, pid: u32, child: &mut Child) -> (u16, String) {
    loop {
        if let Some(status) = child.try_wait().expect("the engine process") {
            let err = read_stderr(child).await;
            panic!("the engine ended ({status}): {err}");
        }
        let text = std::fs::read_to_string(home.join("engine.json")).unwrap_or_default();
        let json: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        let key = std::fs::read_to_string(home.join("engine.key")).unwrap_or_default();
        if json["pid"] == pid && !key.trim().is_empty() {
            let port =
                u16::try_from(json["port"].as_u64().expect("a port")).expect("a port that fits");
            if engine_ready(port).await {
                return (port, key.trim().to_owned());
            }
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn engine_ready(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)).await else {
        return false;
    };
    let request = format!(
        "GET /api/v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.is_ok()
        && answer.starts_with("HTTP/1.1 200")
        && answer.contains("\"status\":\"ready\"")
}

async fn read_stderr(child: &mut Child) -> String {
    let Some(stderr) = child.stderr.as_mut() else {
        return String::new();
    };
    let mut buffer = Vec::new();
    let _ = stderr.read_to_end(&mut buffer).await;
    String::from_utf8_lossy(&buffer).into_owned()
}

fn engine_program() -> PathBuf {
    static BUILD: std::sync::Once = std::sync::Once::new();
    let path = PathBuf::from(env!("CARGO_BIN_EXE_xdl"))
        .with_file_name(format!("xdownloader{}", std::env::consts::EXE_SUFFIX));
    BUILD.call_once(|| {
        if path.exists() {
            return;
        }
        let folder = path
            .parent()
            .and_then(Path::parent)
            .expect("a target folder");
        let built = std::process::Command::new(env!("CARGO"))
            .args([
                "build",
                "--quiet",
                "--package",
                "xdownloader",
                "--target-dir",
            ])
            .arg(folder)
            .status();
        assert!(
            built.is_ok_and(|status| status.success()),
            "build the engine"
        );
    });
    assert!(path.exists(), "the engine program is missing: {path:?}");
    path
}

async fn free_port() -> u16 {
    let socket = TcpListener::bind("127.0.0.1:0").await.expect("a free port");
    socket.local_addr().expect("its address").port()
}

fn revision_of(download: &Value) -> String {
    download["revision"]
        .as_u64()
        .expect("a revision")
        .to_string()
}

fn refused(kind: &str, answer: (u16, Value)) {
    assert_eq!(answer.0, 428, "{kind} status, body {}", answer.1);
    assert_eq!(answer.1["code"], "revision.missing", "{kind}");
}

fn saved(kind: &str, answer: (u16, Value)) {
    assert!(
        (200..300).contains(&answer.0),
        "{kind} status {}, body {}",
        answer.0,
        answer.1
    );
}

/// AC1: the old unquoted value, sent to the real engine, is 428 `revision.missing`.
#[tokio::test]
async fn test_ac1_unquoted_if_match_is_revision_missing() {
    let engine = Engine::start().await;
    let note = engine.create().await;
    let tags = engine.create().await;
    refused(
        "store.ts note",
        engine
            .patch(&note, &revision_of(&note), r#"{"note":"x"}"#)
            .await,
    );
    refused(
        "add.ts tags",
        engine
            .patch(&tags, &revision_of(&tags), r#"{"tags":["3D"]}"#)
            .await,
    );
    engine.stop().await;
}

/// AC1: the store.ts and add.ts requests, with the current revision in quotes, are saved.
#[tokio::test]
async fn test_ac1_quoted_if_match_from_store_and_add_is_saved() {
    let engine = Engine::start().await;
    let note = engine.create().await;
    let tags = engine.create().await;
    let note_tag = format!("\"{}\"", revision_of(&note));
    let tags_tag = format!("\"{}\"", revision_of(&tags));
    saved(
        "store.ts note",
        engine.patch(&note, &note_tag, r#"{"note":"x"}"#).await,
    );
    saved(
        "add.ts tags",
        engine.patch(&tags, &tags_tag, r#"{"tags":["3D"]}"#).await,
    );
    engine.stop().await;
}
