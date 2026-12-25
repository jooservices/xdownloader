//! Capture routes mounted on the real engine: valid captures finish and invalid ones return 422.
use serde_json::{Value, json};

use crate::rig::{Engine, Plan, Script, content};

const LINK: &str = "fake://host/a.bin";

fn valid_capture(link: &str) -> Value {
    json!({
        "link": link,
        "method": "GET",
        "page": "https://example.test/page",
        "headers": [],
        "private": false
    })
}

// AC1
#[tokio::test]
async fn valid_capture_is_queued_listed_and_finishes_ac1() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;

    let (status, capture) = engine
        .call("POST", "/captures", Some(&valid_capture(LINK)))
        .await;
    assert_eq!(status, 201, "{capture}");
    let capture_id = capture["id"].as_str().expect("capture id");
    assert!(capture_id.starts_with("cap_"), "{capture}");
    let download_id = capture["download_id"].as_str().expect("download id");
    assert!(download_id.starts_with("dl_"), "{capture}");
    assert_eq!(capture["state"], "waiting");

    let (list_status, listed) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200, "{listed}");
    assert_eq!(listed["total"], 1, "{listed}");
    assert_eq!(listed["items"][0]["id"], download_id, "{listed}");

    let done = engine.until(download_id, "completed").await;
    assert_eq!(done["done"].as_u64(), Some(1000));
    assert_eq!(engine.saved("a.bin"), content(1000));

    let (read_status, confirmed) = engine
        .call("GET", &format!("/captures/{capture_id}"), None)
        .await;
    assert_eq!(read_status, 200, "{confirmed}");
    assert_eq!(confirmed["state"], "receiving");

    let (drop_status, dropped) = engine
        .call("DELETE", &format!("/captures/{capture_id}"), None)
        .await;
    assert_eq!(drop_status, 409, "{dropped}");
    assert_eq!(dropped["code"], "capture.confirmed");

    let (missing_status, missing) = engine.call("DELETE", "/captures/cap_missing", None).await;
    assert_eq!(missing_status, 404, "{missing}");
    assert_eq!(missing["code"], "capture.missing");

    engine.end().await;
}

// AC2
#[tokio::test]
async fn capture_without_link_answers_link_invalid_ac2() {
    let script = Script::new(Plan::file(1000));
    let engine = Engine::start(&script).await;

    let empty_link = valid_capture("");
    let (status, problem) = engine.call("POST", "/captures", Some(&empty_link)).await;
    assert_eq!(status, 422, "{problem}");
    assert_eq!(problem["code"], "link.invalid");

    let missing_link = json!({
        "method": "GET",
        "page": "https://example.test/page",
        "headers": [],
        "private": false
    });
    let (status, problem) = engine.call("POST", "/captures", Some(&missing_link)).await;
    assert_eq!(status, 422, "{problem}");
    assert_eq!(problem["code"], "link.invalid");

    let (list_status, listed) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200, "{listed}");
    assert_eq!(listed["total"], 0, "{listed}");

    engine.end().await;
}

// ---------- Real HTTP source 403 fallback end-to-end tests (XDWL-301) ----------

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use xd_core::control::Stop;
use xd_core::module::{Context, Contributions, Manifest, Module, ModuleError};
use xd_lane_direct::DirectLane;
use xd_platform_os::fake::FakeOs;
use xd_runtime::{Computer, Options, serve};
use xd_source_http::HttpSource;

struct HttpPack;

#[async_trait]
impl Module for HttpPack {
    fn manifest(&self) -> Manifest {
        Manifest {
            id: "http-pack",
            requires: &[],
            capabilities: &[],
            settings_schema: "{}",
        }
    }

    async fn start(&self, _cx: Context) -> Result<Contributions, ModuleError> {
        let mut adds = Contributions::default();
        adds.sources.push(Arc::new(HttpSource::new()));
        adds.lanes.push(Arc::new(DirectLane));
        Ok(adds)
    }
}

#[derive(Clone, Debug)]
struct SeenHttp {
    headers: Vec<(String, String)>,
}

impl SeenHttp {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

type HttpHandler = Arc<dyn Fn(&SeenHttp) -> (u16, Vec<u8>) + Send + Sync>;

struct LocalHttpServer {
    port: u16,
    seen: Arc<Mutex<Vec<SeenHttp>>>,
    task: tokio::task::JoinHandle<()>,
}

impl LocalHttpServer {
    async fn start(handler: HttpHandler) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_ref = Arc::clone(&seen);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                let seen_ref = Arc::clone(&seen_ref);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0_u8; 1024];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        let Ok(n) = stream.read(&mut chunk).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                    }
                    let text = String::from_utf8_lossy(&buf);
                    let headers = text
                        .split("\r\n")
                        .skip(1)
                        .take_while(|line| !line.is_empty())
                        .filter_map(|line| line.split_once(':'))
                        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                        .collect();
                    let req = SeenHttp { headers };
                    seen_ref.lock().unwrap().push(req.clone());
                    let (status, full_body) = handler(&req);
                    let reply = build_http_reply(status, &full_body, req.header("range"));
                    let _ = stream.write_all(&reply).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self { port, seen, task }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn requests(&self) -> Vec<SeenHttp> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for LocalHttpServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn build_http_reply(status: u16, full_body: &[u8], range: Option<&str>) -> Vec<u8> {
    if status != 200 {
        return format!(
            "HTTP/1.1 {status} Refused\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        )
        .into_bytes();
    }
    let total = full_body.len();
    if let Some(span) = range.and_then(|r| r.strip_prefix("bytes="))
        && let Some((a, b)) = span.split_once('-')
        && let (Ok(start), Ok(end)) = (a.parse::<usize>(), b.parse::<usize>())
    {
        let last = end.min(total.saturating_sub(1));
        let slice = &full_body[start..=last];
        let mut head = format!(
            "HTTP/1.1 206 Partial Content\r\nAccept-Ranges: bytes\r\n\
             Content-Range: bytes {start}-{last}/{total}\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n",
            slice.len()
        )
        .into_bytes();
        head.extend_from_slice(slice);
        return head;
    }
    let mut head = format!(
        "HTTP/1.1 200 OK\r\nAccept-Ranges: bytes\r\nContent-Length: {total}\r\n\
         Connection: close\r\n\r\n"
    )
    .into_bytes();
    head.extend_from_slice(full_body);
    head
}

struct HttpEngine {
    dir: tempfile::TempDir,
    port: u16,
    key: String,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<Result<(), xd_runtime::StartError>>,
}

impl HttpEngine {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let free = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let (stop, rx) = watch::channel(false);
        let options = Options {
            home: home.clone(),
            port,
            open_browser: false,
            web_dir: None,
            listen: None,
        };
        let computer = Computer {
            os: Arc::new(FakeOs::default()),
            folder: dir.path().join("downloads"),
        };
        let all: Vec<Arc<dyn Module>> = vec![Arc::new(HttpPack)];
        let task = tokio::spawn(serve(options, Stop(rx), all, computer));
        for _ in 0..500 {
            if std::fs::read_to_string(home.join("engine.json")).is_ok_and(|t| t.contains("pid")) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let key = std::fs::read_to_string(home.join("engine.key")).unwrap();
        Self {
            dir,
            port,
            key,
            stop,
            task,
        }
    }

    async fn call(&self, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
        let payload = body.map(Value::to_string).unwrap_or_default();
        let raw = [
            format!("{method} /api/v1{path} HTTP/1.1"),
            "Host: 127.0.0.1".to_owned(),
            format!("Authorization: Bearer {}", self.key),
            "Content-Type: application/json".to_owned(),
            format!("Content-Length: {}", payload.len()),
            "Connection: close".to_owned(),
        ]
        .join("\r\n");
        let mut conn = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        conn.write_all(format!("{raw}\r\n\r\n{payload}").as_bytes())
            .await
            .unwrap();
        let mut resp = Vec::new();
        conn.read_to_end(&mut resp).await.unwrap();
        let text = String::from_utf8(resp).unwrap();
        let (head, json_body) = text.split_once("\r\n\r\n").unwrap();
        let code = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (code, serde_json::from_str(json_body).unwrap_or(Value::Null))
    }

    async fn open_events(&self) -> TcpStream {
        let request = format!(
            "GET /api/v1/events HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {}\r\n\r\n",
            self.key
        );
        let mut socket = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        socket
    }

    async fn end(self) {
        self.stop.send(true).unwrap();
        self.task.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn real_http_source_403_tries_plain_then_full_headers_then_returns_ac1() {
    let server = LocalHttpServer::start(Arc::new(|_| (403, Vec::new()))).await;
    let engine = HttpEngine::start().await;
    let mut sse = engine.open_events().await;

    let link = server.url("/locked.bin");
    let body = json!({
        "link": link,
        "method": "GET",
        "page": "https://site.test/dl",
        "headers": [
            {"name": "Cookie", "value": "sid=1"},
            {"name": "User-Agent", "value": "BrowserUA/123"},
            {"name": "Accept", "value": "*/*"}
        ],
        "name": "locked.bin",
        "private": false
    });
    let (status, created) = engine.call("POST", "/captures", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();

    // Wait for capture.return over the real SSE stream without polling GET /captures/{id}.
    let mut stream_text = String::new();
    let mut buf = [0_u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !stream_text.contains("capture.return") {
        let n = tokio::time::timeout_at(deadline, sse.read(&mut buf))
            .await
            .expect("capture.return SSE timeout")
            .unwrap();
        assert!(n > 0);
        stream_text.push_str(&String::from_utf8_lossy(&buf[..n]));
    }
    assert!(stream_text.contains(&capture_id), "{stream_text}");
    assert!(stream_text.contains(&link), "{stream_text}");

    tokio::time::sleep(Duration::from_millis(100)).await;
    let reqs = server.requests();
    assert_eq!(reqs.len(), 2, "{reqs:?}");
    assert_eq!(reqs[0].header("cookie"), Some("sid=1"));
    assert_eq!(reqs[0].header("referer"), None);
    assert_ne!(reqs[0].header("user-agent"), Some("BrowserUA/123"));
    assert_eq!(reqs[1].header("cookie"), Some("sid=1"));
    assert_eq!(reqs[1].header("referer"), Some("https://site.test/dl"));
    assert_eq!(reqs[1].header("user-agent"), Some("BrowserUA/123"));
    assert_eq!(reqs[1].header("accept"), Some("*/*"));

    let (get_status, got) = engine
        .call("GET", &format!("/captures/{capture_id}"), None)
        .await;
    assert_eq!(get_status, 200);
    assert_eq!(got["state"], "refused");
    assert_eq!(got["reason"], "source.refused");

    engine.end().await;
}

#[tokio::test]
async fn real_http_source_403_without_referer_succeeds_on_second_try_ac2() {
    let payload: Vec<u8> = (0_u32..2048).map(|i| (i % 251) as u8).collect();
    let expected = payload.clone();
    let server = LocalHttpServer::start(Arc::new(move |req| {
        if req.header("referer") == Some("https://site.test/page") {
            (200, payload.clone())
        } else {
            (403, Vec::new())
        }
    }))
    .await;
    let engine = HttpEngine::start().await;

    let link = server.url("/ok.bin");
    let body = json!({
        "link": link,
        "method": "GET",
        "page": "https://site.test/page",
        "headers": [{"name": "User-Agent", "value": "BrowserUA/123"}],
        "name": "ok.bin",
        "private": false
    });
    let (status, created) = engine.call("POST", "/captures", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();

    // Wait for the downloaded file to appear and capture to reach receiving.
    let mut state = Value::Null;
    for _ in 0..500 {
        let (_, got) = engine
            .call("GET", &format!("/captures/{capture_id}"), None)
            .await;
        if got["state"] == "receiving" {
            state = got;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(state["state"], "receiving", "{state}");

    // Wait until final file is published on disk with exact bytes.
    let target = engine.dir.path().join("downloads").join("ok.bin");
    for _ in 0..500 {
        if target.is_file() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(std::fs::read(&target).unwrap(), expected);

    let reqs = server.requests();
    assert!(reqs.len() >= 2, "{reqs:?}");
    assert_eq!(reqs[0].header("referer"), None);
    assert_eq!(reqs[1].header("referer"), Some("https://site.test/page"));

    engine.end().await;
}
