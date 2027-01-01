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
        "private": false,
        "force": true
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
        let (stop, rx) = watch::channel(false);
        let options = Options {
            rule_keys: Vec::new(),
            home: home.clone(),
            port: 0,
            open_browser: false,
            web_dir: None,
            listen: Some(xd_runtime::http::Listen {
                address: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
                allow_remote: false,
            }),
        };
        let computer = Computer {
            os: Arc::new(FakeOs::default()),
            folder: dir.path().join("downloads"),
        };
        let all: Vec<Arc<dyn Module>> = vec![Arc::new(HttpPack)];
        let mut task = tokio::spawn(serve(options, Stop(rx), all, computer));
        let port = loop {
            if let Some(file) = xd_runtime::EngineFile::read(&home)
                && file.pid == std::process::id()
                && file.port > 0
            {
                break file.port;
            }
            tokio::select! {
                result = &mut task => panic!("the engine ended before readiness: {result:?}"),
                () = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        };
        let key = std::fs::read_to_string(home.join("engine.key")).unwrap();
        let engine = Self {
            dir,
            port,
            key,
            stop,
            task,
        };
        // A file of an unknown type stays in the default folder, as these tests expect.
        engine.call("DELETE", "/categories/c_other", None).await;
        engine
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

/// Reads HTTP response headers, decodes chunked or plain SSE frames, and returns the first
/// parsed `Event` JSON matching `predicate`.
async fn read_sse_event(stream: &mut TcpStream, predicate: impl Fn(&Value) -> bool) -> Value {
    let mut raw = Vec::new();
    let mut buf = [0_u8; 4096];
    let head_end = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut buf).await.unwrap();
        assert!(n > 0, "SSE closed before headers");
        raw.extend_from_slice(&buf[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
    let chunked = head.contains("transfer-encoding: chunked");
    let mut encoded = raw[head_end + 4..].to_vec();
    let mut decoded = String::new();
    loop {
        if chunked {
            decode_chunks(&mut encoded, &mut decoded);
        } else {
            decoded.push_str(&String::from_utf8_lossy(&encoded));
            encoded.clear();
        }
        if let Some(found) = take_matching_frame(&mut decoded, &predicate) {
            return found;
        }
        let n = stream.read(&mut buf).await.unwrap();
        assert!(n > 0, "SSE closed before matching event");
        encoded.extend_from_slice(&buf[..n]);
    }
}

fn decode_chunks(encoded: &mut Vec<u8>, out: &mut String) {
    loop {
        let Some(size_end) = encoded.windows(2).position(|w| w == b"\r\n") else {
            return;
        };
        let size_text = String::from_utf8_lossy(&encoded[..size_end]);
        let size = usize::from_str_radix(size_text.trim(), 16).unwrap_or(0);
        let data_start = size_end + 2;
        if encoded.len() < data_start + size + 2 {
            return;
        }
        out.push_str(&String::from_utf8_lossy(
            &encoded[data_start..data_start + size],
        ));
        encoded.drain(..data_start + size + 2);
    }
}

fn take_matching_frame(decoded: &mut String, predicate: &impl Fn(&Value) -> bool) -> Option<Value> {
    while let Some(end) = decoded.find("\n\n") {
        let frame: String = decoded.drain(..end + 2).collect();
        let data: Vec<&str> = frame
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .collect();
        if data.is_empty() {
            continue;
        }
        if let Ok(parsed) = serde_json::from_str::<Value>(&data.join("\n"))
            && predicate(&parsed)
        {
            return Some(parsed);
        }
    }
    None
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
        "private": false,
        "force": true
    });
    let (status, created) = engine.call("POST", "/captures", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();

    // Wait for a complete capture.return SSE frame and parse its JSON without polling GET /captures/{id}.
    let event = read_sse_event(&mut sse, |val| {
        val["kind"] == "module" && val["name"] == "capture.return"
    })
    .await;
    assert_eq!(event["version"], 1);
    assert_eq!(event["subject"], capture_id);
    assert_eq!(event["data"]["link"], link);
    assert_eq!(
        event["data"]["tried"],
        json!(["full_headers", "browser_like"])
    );

    tokio::time::sleep(Duration::from_millis(100)).await;
    let reqs = server.requests();
    // Three tries of the engine (the third is the browser-like connection), then one look at the
    // last answer: it was no human check.
    assert_eq!(reqs.len(), 4, "{reqs:?}");
    assert_eq!(reqs[2].header("cookie"), Some("sid=1"));
    assert_eq!(reqs[2].header("user-agent"), Some("BrowserUA/123"));
    assert_eq!(reqs[3].header("user-agent"), Some("BrowserUA/123"));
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
    let mut sse = engine.open_events().await;

    let link = server.url("/ok.bin");
    let body = json!({
        "link": link,
        "method": "GET",
        "page": "https://site.test/page",
        "headers": [{"name": "User-Agent", "value": "BrowserUA/123"}],
        "name": "ok.bin",
        "private": false,
        "force": true
    });
    let (status, created) = engine.call("POST", "/captures", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();

    // Wait for completion over SSE without polling GET /captures/{id} (so only the watcher can retry).
    let completed = read_sse_event(&mut sse, |val| {
        assert_ne!(
            val["name"], "capture.return",
            "capture.return must not be emitted when second try succeeds"
        );
        val["kind"] == "completed"
    })
    .await;
    assert!(completed["id"].is_string());

    // Final file is complete on disk with exact bytes.
    let target = engine.dir.path().join("downloads").join("ok.bin");
    assert_eq!(std::fs::read(&target).unwrap(), expected);

    // Query GET /captures/{id} once after completion.
    let (get_status, got) = engine
        .call("GET", &format!("/captures/{capture_id}"), None)
        .await;
    assert_eq!(get_status, 200);
    assert_eq!(got["state"], "receiving", "{got}");
    assert_eq!(got["reason"], Value::Null);

    let reqs = server.requests();
    assert!(reqs.len() >= 2, "{reqs:?}");
    assert_eq!(reqs[0].header("referer"), None);
    assert_eq!(reqs[1].header("referer"), Some("https://site.test/page"));

    engine.end().await;
}

// ---------- Browser proxy integration tests (XDWL-519) ----------

struct FakeHttpProxy {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}

impl FakeHttpProxy {
    async fn start() -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_ref = Arc::clone(&seen);
        let task = tokio::spawn(async move {
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    break;
                };
                let seen_ref = Arc::clone(&seen_ref);
                tokio::spawn(handle_proxy_conn(stream, seen_ref));
            }
        });
        Self { port, seen, task }
    }

    fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

impl Drop for FakeHttpProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_head(stream: &mut TcpStream) -> Option<(Vec<u8>, usize)> {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 1024];
    loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            return Some((buf, pos + 4));
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

async fn handle_proxy_conn(mut client: TcpStream, seen: Arc<Mutex<Vec<String>>>) {
    let Some((buf, head_end)) = read_head(&mut client).await else {
        return;
    };
    let head = String::from_utf8_lossy(&buf[..head_end]);
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return;
    };
    seen.lock().unwrap().push(format!("{method} {target}"));
    let Some(rest) = target.strip_prefix("http://") else {
        return;
    };
    let (authority, path) = rest.find('/').map_or((rest, "/"), |i| rest.split_at(i));
    let Ok(mut upstream) = TcpStream::connect(authority).await else {
        return;
    };
    let mut forwarded = format!("{method} {path} {version}\r\n");
    for line in lines.take_while(|line| !line.is_empty()) {
        forwarded.push_str(line);
        forwarded.push_str("\r\n");
    }
    forwarded.push_str("\r\n");
    if upstream.write_all(forwarded.as_bytes()).await.is_err() {
        return;
    }
    if !buf[head_end..].is_empty() && upstream.write_all(&buf[head_end..]).await.is_err() {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

async fn wait_capture_completed(
    engine: &HttpEngine,
    sse: &mut TcpStream,
    capture_id: &str,
    file_name: &str,
    expected: &[u8],
) {
    let completed = read_sse_event(sse, |val| val["kind"] == "completed").await;
    assert!(completed["id"].is_string());
    let target = engine.dir.path().join("downloads").join(file_name);
    assert_eq!(std::fs::read(&target).unwrap(), expected);
    let (get_status, got) = engine
        .call("GET", &format!("/captures/{capture_id}"), None)
        .await;
    assert_eq!(get_status, 200);
    assert_eq!(got["state"], "receiving", "{got}");
}

async fn download_via_capture_proxy(
    file_name: &str,
    payload: Vec<u8>,
    bypass: &[&str],
) -> (String, Vec<String>, Vec<SeenHttp>) {
    let expected = payload.clone();
    let server = LocalHttpServer::start(Arc::new(move |_| (200, payload.clone()))).await;
    let proxy = FakeHttpProxy::start().await;
    let engine = HttpEngine::start().await;
    let mut sse = engine.open_events().await;

    let link = server.url(&format!("/{file_name}"));
    let body = json!({
        "link": link,
        "method": "GET",
        "page": "https://site.test/dl",
        "headers": [],
        "name": file_name,
        "private": false,
        "force": true,
        "proxy": {
            "type": "http",
            "host": "127.0.0.1",
            "port": proxy.port,
            "bypass": bypass
        }
    });
    let (status, created) = engine.call("POST", "/captures", Some(&body)).await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();
    wait_capture_completed(&engine, &mut sse, &capture_id, file_name, &expected).await;

    let proxied = proxy.requests();
    let direct = server.requests();
    engine.end().await;
    (link, proxied, direct)
}

#[tokio::test]
async fn capture_with_fixed_http_proxy_downloads_through_proxy_ac1() {
    let payload: Vec<u8> = (0_u32..4096).map(|i| (i % 251) as u8).collect();
    let (link, seen, _) = download_via_capture_proxy("proxied.bin", payload, &[]).await;
    assert!(!seen.is_empty(), "expected fake proxy to see the request");
    assert!(
        seen.iter().all(|req| req == &format!("GET {link}")),
        "{seen:?}"
    );
}

#[tokio::test]
async fn capture_with_host_in_bypass_connects_directly_ac2() {
    let payload: Vec<u8> = (0_u32..4096).map(|i| ((i + 7) % 251) as u8).collect();
    let (_, proxied, direct) =
        download_via_capture_proxy("direct.bin", payload, &["127.0.0.1"]).await;
    assert!(
        proxied.is_empty(),
        "fake proxy should see nothing when host is bypassed: {proxied:?}"
    );
    assert!(!direct.is_empty());
}

#[tokio::test]
async fn capture_with_pac_proxy_is_refused_without_connecting() {
    let server = LocalHttpServer::start(Arc::new(|_| (200, b"data".to_vec()))).await;
    let engine = HttpEngine::start().await;

    let body = json!({
        "link": server.url("/pac.bin"),
        "method": "GET",
        "page": "https://site.test/dl",
        "headers": [],
        "name": "pac.bin",
        "private": false,
        "force": true,
        "proxy": {
            "type": "pac",
            "pac_url": "https://proxy.test/rules.pac",
            "bypass": []
        }
    });
    let (status, problem) = engine.call("POST", "/captures", Some(&body)).await;
    assert_eq!(status, 403, "{problem}");
    assert_eq!(problem["code"], "capture.refused");
    assert_eq!(problem["values"]["reason"], "proxy.refused");

    let (list_status, listed) = engine.call("GET", "/downloads", None).await;
    assert_eq!(list_status, 200);
    assert_eq!(listed["total"], 0, "{listed}");
    assert!(server.requests().is_empty());

    engine.end().await;
}

#[tokio::test]
async fn capture_403_fallback_keeps_fixed_http_proxy_on_retry() {
    let payload: Vec<u8> = (0_u32..1024).map(|i| (i % 251) as u8).collect();
    let expected = payload.clone();
    let server = LocalHttpServer::start(Arc::new(move |req| {
        if req.header("referer") == Some("https://site.test/page") {
            (200, payload.clone())
        } else {
            (403, Vec::new())
        }
    }))
    .await;
    let proxy = FakeHttpProxy::start().await;
    let engine = HttpEngine::start().await;
    let mut sse = engine.open_events().await;

    let link = server.url("/retry.bin");
    let body = json!({
        "link": link,
        "method": "GET",
        "page": "https://site.test/page",
        "headers": [{"name": "User-Agent", "value": "BrowserUA/123"}],
        "name": "retry.bin",
        "private": false,
        "force": true,
        "proxy": {
            "type": "http",
            "host": "127.0.0.1",
            "port": proxy.port,
            "bypass": []
        }
    });
    let (status, created) = engine.call("POST", "/captures", Some(&body)).await;
    assert_eq!(status, 201, "{created}");

    let completed = read_sse_event(&mut sse, |val| val["kind"] == "completed").await;
    assert!(completed["id"].is_string());

    let target = engine.dir.path().join("downloads").join("retry.bin");
    assert_eq!(std::fs::read(&target).unwrap(), expected);
    assert!(
        proxy.requests().len() >= 2,
        "both plain and fallback retry must use the proxy: {:?}",
        proxy.requests()
    );

    engine.end().await;
}
