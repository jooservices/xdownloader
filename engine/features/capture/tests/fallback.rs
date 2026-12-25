//! On HTTP 403 (`source.refused`), the engine tries plain, then full browser headers, then
//! returns the download to the browser with `capture.return`.
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::Method;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use tower::ServiceExt;
use xd_api_kit::{ApiState, assemble_guarded};
use xd_core::control::{
    ControlError, Desired, Downloads, Event, Events, Failure, New, Page, Patch, Query, Snapshot,
    State, Stop,
};
use xd_core::files::Removal;
use xd_core::resume::Mark;
use xd_core::source::{Item, Probe};
use xd_core::supervisor::{Keep, Report, Supervisor, Work};
use xd_core::transition::Signal;
use xd_feature_capture::app::fallback::watch as watch_fallback;
use xd_feature_capture::domain::fallback::{
    REFUSED, RETURN_EVENT, Try, after, full_headers, plain_headers,
};
use xd_store_kit::{Pool, stored_events};

// ---------- Pure unit tests of domain::fallback ----------

#[test]
fn test_after_sequences_without_browser_like() {
    let refused = Failure::new(REFUSED).with("status", 403);
    let cases: &[(&[Try], Option<Try>)] = &[
        (&[], Some(Try::FullHeaders)),
        (&[Try::FullHeaders], Some(Try::Browser)),
        (&[Try::FullHeaders, Try::Browser], None),
        (&[Try::FullHeaders, Try::BrowserLike], Some(Try::Browser)),
        (&[Try::FullHeaders, Try::BrowserLike, Try::Browser], None),
    ];
    for (tried, expected) in cases {
        assert_eq!(after(tried, &refused, false), *expected, "{tried:?}");
    }
}

#[test]
fn test_after_sequences_with_browser_like() {
    let refused = Failure::new(REFUSED).with("status", 403);
    let cases: &[(&[Try], Option<Try>)] = &[
        (&[], Some(Try::FullHeaders)),
        (&[Try::FullHeaders], Some(Try::BrowserLike)),
        (&[Try::FullHeaders, Try::BrowserLike], Some(Try::Browser)),
        (&[Try::FullHeaders, Try::BrowserLike, Try::Browser], None),
        (&[Try::FullHeaders, Try::Browser], None),
        (&[Try::BrowserLike], Some(Try::Browser)),
        (&[Try::Browser], None),
    ];
    for (tried, expected) in cases {
        assert_eq!(after(tried, &refused, true), *expected, "{tried:?}");
    }
}

#[test]
fn test_after_ignores_non_refused_failures() {
    for code in [
        "source.missing",
        "source.sign_in",
        "source.busy",
        "disk.full",
        "download.failed",
    ] {
        let failure = Failure::new(code);
        for can_be_like in [false, true] {
            assert_eq!(after(&[], &failure, can_be_like), None, "{code}");
            assert_eq!(
                after(&[Try::FullHeaders], &failure, can_be_like),
                None,
                "{code}"
            );
        }
    }
}

#[test]
fn test_try_names_round_trip() {
    for way in [Try::FullHeaders, Try::BrowserLike, Try::Browser] {
        assert_eq!(Try::of(way.name()), Some(way));
    }
    assert_eq!(Try::of("unknown"), None);
}

#[test]
fn test_plain_and_full_headers_shaping() {
    let browser = vec![
        ("Cookie".to_owned(), "sid=1".to_owned()),
        ("authorization".to_owned(), "Bearer tok".to_owned()),
        ("User-Agent".to_owned(), "Browser/1.0".to_owned()),
        ("Accept".to_owned(), "*/*".to_owned()),
        ("Origin".to_owned(), "https://site.test".to_owned()),
        ("Sec-Fetch-Site".to_owned(), "same-origin".to_owned()),
    ];
    assert_eq!(
        plain_headers(&browser),
        vec![
            ("Cookie".to_owned(), "sid=1".to_owned()),
            ("authorization".to_owned(), "Bearer tok".to_owned()),
        ]
    );

    // Adds Referer from page when browser did not send one.
    let full = full_headers(&browser, Some("https://site.test/page"));
    assert_eq!(full.len(), browser.len() + 1);
    assert_eq!(
        full.last().unwrap(),
        &("Referer".to_owned(), "https://site.test/page".to_owned())
    );

    // Keeps browser Referer untouched when browser already sent one.
    let mut with_referer = browser.clone();
    with_referer.push((
        "referer".to_owned(),
        "https://site.test/browser-ref".to_owned(),
    ));
    let kept = full_headers(&with_referer, Some("https://site.test/page"));
    assert_eq!(kept, with_referer);

    // Does not add Referer when page is empty or missing.
    assert_eq!(full_headers(&browser, None), browser);
    assert_eq!(full_headers(&browser, Some("")), browser);
}

// ---------- Local HTTP test server ----------

#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

type Handler = Arc<dyn Fn(&Seen) -> (u16, Vec<u8>) + Send + Sync>;

struct TestServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Seen>>>,
    task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start(handler: Handler) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let seen_ref = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let handler = Arc::clone(&handler);
                let seen_ref = Arc::clone(&seen_ref);
                tokio::spawn(async move {
                    let Some(req) = read_http_request(&mut stream).await else {
                        return;
                    };
                    seen_ref.lock().unwrap().push(req.clone());
                    let (status, body) = handler(&req);
                    let reply = format!(
                        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        Self {
            addr,
            requests,
            task,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.addr.port())
    }

    fn seen(&self) -> Vec<Seen> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_http_request(stream: &mut TcpStream) -> Option<Seen> {
    let mut buf = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let headers = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    Some(Seen {
        method,
        path,
        headers,
    })
}

// ---------- Mini engine harness (real Supervisor + real SQLite + real TCP HTTP) ----------

struct MemKeep {
    pool: Pool,
    snapshots: Mutex<HashMap<String, Snapshot>>,
}

#[async_trait]
impl Keep for MemKeep {
    async fn save(
        &self,
        download: &Snapshot,
        _mark: Option<&Mark>,
        events: &[Event],
    ) -> Result<(), Failure> {
        self.snapshots
            .lock()
            .unwrap()
            .insert(download.id.clone(), download.clone());
        let events = events.to_vec();
        self.pool
            .write(move |tx| {
                for event in &events {
                    xd_store_kit::append(tx, event)?;
                }
                Ok(())
            })
            .await
            .map_err(|e| Failure::new(e.code()))
    }
}

struct HttpWork {
    dir: PathBuf,
    bodies: Mutex<HashMap<String, Vec<u8>>>,
}

impl HttpWork {
    async fn fetch(&self, d: &Snapshot) -> Result<Vec<u8>, Failure> {
        let rest = d.request.link.strip_prefix("http://").unwrap();
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (name, port) = host.split_once(':').unwrap();
        let port: u16 = port.parse().unwrap();
        let mut stream = TcpStream::connect((name, port))
            .await
            .map_err(|_| Failure::new("source.unreachable"))?;
        let mut raw = format!("{} /{path} HTTP/1.1\r\nHost: {host}\r\n", d.request.method);
        let mut has_ua = false;
        for (k, v) in &d.request.headers {
            if k.eq_ignore_ascii_case("user-agent") {
                has_ua = true;
            }
            raw.push_str(&format!("{k}: {v}\r\n"));
        }
        if !has_ua {
            raw.push_str("User-Agent: xdownloader/0.1.0\r\n");
        }
        raw.push_str("Connection: close\r\n\r\n");
        stream.write_all(raw.as_bytes()).await.unwrap();
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await.unwrap();
        let split = reply
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("http reply");
        let head = String::from_utf8_lossy(&reply[..split]);
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split(' ')
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let body = reply[split + 4..].to_vec();
        match status {
            200 | 206 => Ok(body),
            401 => Err(Failure::new("source.sign_in")),
            404 | 410 => Err(Failure::new("source.missing")),
            other => Err(Failure::new(REFUSED).with("status", other)),
        }
    }
}

#[async_trait]
impl Work for HttpWork {
    async fn probe(&self, download: &Snapshot) -> Result<Probe, Failure> {
        let body = self.fetch(download).await?;
        let size = body.len() as u64;
        self.bodies
            .lock()
            .unwrap()
            .insert(download.id.clone(), body);
        Ok(Probe {
            items: vec![Item {
                name: download.name.clone(),
                size: Some(size),
                validator: None,
                modified: None,
                content_type: None,
                digests: vec![],
                mirrors: vec![],
            }],
            resumable: true,
        })
    }

    async fn load(
        &self,
        download: &Snapshot,
        _probe: Probe,
        _mark: Option<Mark>,
        _stop: Stop,
        report: Report,
    ) {
        let body = self
            .bodies
            .lock()
            .unwrap()
            .remove(&download.id)
            .unwrap_or_default();
        std::fs::write(self.dir.join(&download.name), &body).unwrap();
        self.bodies
            .lock()
            .unwrap()
            .insert(download.id.clone(), body);
        report.signal(Signal::Checkpoint).await;
        report.signal(Signal::Finished).await;
    }

    async fn progress(&self, download: &Snapshot) -> Option<(u64, Mark)> {
        let len = self.bodies.lock().unwrap().get(&download.id)?.len() as u64;
        Some((
            len,
            Mark {
                version: 1,
                validator: None,
                size: Some(len),
                modified: None,
                pieces: vec![],
            },
        ))
    }

    async fn publish(&self, _download: &Snapshot) -> Result<(), Failure> {
        Ok(())
    }
}

struct LiveDownloads {
    keep: Arc<MemKeep>,
    supervisor: Supervisor,
    next: Mutex<u64>,
}

#[async_trait]
impl Downloads for LiveDownloads {
    async fn add(&self, new: New) -> Result<String, ControlError> {
        let id = {
            let mut n = self.next.lock().unwrap();
            *n += 1;
            format!("dl_{}", *n)
        };
        let name = new
            .target
            .name
            .clone()
            .unwrap_or_else(|| "file.bin".to_owned());
        let snapshot = Snapshot {
            id: id.clone(),
            name,
            target: new.target,
            request: new.request,
            desired: new.desired,
            state: State::Queued,
            hold: None,
            paused_by: None,
            done: 0,
            size: None,
            owner: new.owner,
            by: new.by,
            group: new.group,
            plan: new.plan,
            failure: None,
            added_at: 0,
            revision: 1,
        };
        self.keep
            .snapshots
            .lock()
            .unwrap()
            .insert(id.clone(), snapshot.clone());
        self.supervisor.adopt(snapshot, None).await;
        Ok(id)
    }

    async fn get(&self, id: &str) -> Option<Snapshot> {
        self.keep.snapshots.lock().unwrap().get(id).cloned()
    }
    async fn remove(
        &self,
        id: &str,
        _: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        self.keep.snapshots.lock().unwrap().remove(id);
        Ok(())
    }
    async fn list(&self, _: Query) -> Page {
        Page::default()
    }
    async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        unreachable!("set unused in capture fallback test")
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        unreachable!("hold unused in capture fallback test")
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        unreachable!("clear unused in capture fallback test")
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        unreachable!("patch unused in capture fallback test")
    }
}

struct Harness {
    dir: TempDir,
    pool: Pool,
    api: ApiState,
    stop: watch::Sender<bool>,
    watcher: tokio::task::JoinHandle<()>,
}

impl Harness {
    async fn start() -> Self {
        let dir = TempDir::new().unwrap();
        let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
        xd_store_kit::prepare(&pool).await.unwrap();
        xd_feature_capture::prepare(&pool).await.unwrap();
        let events = Events(broadcast::channel(64).0);
        let keep = Arc::new(MemKeep {
            pool: pool.clone(),
            snapshots: Mutex::default(),
        });
        let work = Arc::new(HttpWork {
            dir: dir.path().to_path_buf(),
            bodies: Mutex::default(),
        });
        let supervisor = Supervisor::new(keep.clone(), work, events.clone());
        let downloads: Arc<dyn Downloads> = Arc::new(LiveDownloads {
            keep,
            supervisor,
            next: Mutex::new(0),
        });
        let (stop, stop_rx) = watch::channel(false);
        let watcher = tokio::spawn(watch_fallback(
            pool.clone(),
            downloads.clone(),
            events.clone(),
            Stop(stop_rx),
        ));
        let api = ApiState {
            downloads,
            pool: pool.clone(),
            events,
        };
        Self {
            dir,
            pool,
            api,
            stop,
            watcher,
        }
    }

    async fn call(
        &self,
        method: Method,
        uri: &str,
        key: Option<&str>,
        body: Option<&Value>,
    ) -> (u16, Value) {
        let (router, _) = assemble_guarded(
            vec![xd_feature_capture::http::captures::routes()],
            self.api.clone(),
        );
        let mut req = axum::http::Request::builder()
            .method(method)
            .uri(format!("/api/v1{uri}"));
        if let Some(key) = key {
            req = req.header("idempotency-key", key);
        }
        let body = body.map(Value::to_string).unwrap_or_default();
        let resp = router
            .oneshot(req.body(axum::body::Body::from(body)).unwrap())
            .await
            .unwrap();
        let status = resp.status().as_u16();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = self.watcher.await;
    }
}

fn capture_body(link: &str, name: &str, page: &str, headers: Value) -> Value {
    json!({
        "link": link,
        "method": "GET",
        "page": page,
        "headers": headers,
        "size": null,
        "name": name,
        "private": false
    })
}

// ---------- Integration tests (AC1, AC2, non-403) ----------

#[tokio::test]
async fn test_refused_tries_plain_then_full_headers_then_returns_to_browser_ac1() {
    let server = TestServer::start(Arc::new(|_| (403, Vec::new()))).await;
    let harness = Harness::start().await;
    let mut rx = harness.api.events.0.subscribe();

    let link = server.url("/secret.zip");
    let body = capture_body(
        &link,
        "secret.zip",
        "https://site.test/download-page",
        json!([
            {"name": "Cookie", "value": "sid=abc"},
            {"name": "Authorization", "value": "Bearer tok"},
            {"name": "User-Agent", "value": "BrowserAgent/99.0"},
            {"name": "Accept", "value": "application/octet-stream"},
            {"name": "Origin", "value": "https://site.test"},
            {"name": "Sec-Fetch-Mode", "value": "navigate"}
        ]),
    );

    // POST /captures once; do NOT poll GET /captures/{id} until capture.return arrives!
    let (status, created) = harness
        .call(Method::POST, "/captures", Some("k-ac1"), Some(&body))
        .await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();

    // Wait for capture.return from the engine without polling GET /captures/{id}.
    let returned = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(Event::Module {
                name,
                version,
                subject,
                data,
            }) = rx.recv().await
                && name == RETURN_EVENT
            {
                return (version, subject, data);
            }
        }
    })
    .await
    .expect("capture.return was not published");

    assert_eq!(returned.0, 1);
    assert_eq!(returned.1, capture_id);
    assert_eq!(returned.2, json!({ "link": link }));

    // Ensure no third engine request happens (BrowserLike is off).
    tokio::time::sleep(Duration::from_millis(80)).await;

    let seen = server.seen();
    assert_eq!(
        seen.len(),
        2,
        "expected exactly 2 engine requests: {seen:?}"
    );

    // 1st request: plain — only session headers (Cookie, Authorization), no Referer or browser UA/Accept/Origin/Sec-*.
    assert_eq!(seen[0].method, "GET");
    assert_eq!(seen[0].path, "/secret.zip");
    assert_eq!(seen[0].header("cookie"), Some("sid=abc"));
    assert_eq!(seen[0].header("authorization"), Some("Bearer tok"));
    assert_eq!(seen[0].header("referer"), None);
    assert_ne!(seen[0].header("user-agent"), Some("BrowserAgent/99.0"));
    assert_eq!(seen[0].header("accept"), None);
    assert_eq!(seen[0].header("origin"), None);
    assert_eq!(seen[0].header("sec-fetch-mode"), None);

    // 2nd request: full headers — all browser headers + Referer derived from page.
    assert_eq!(seen[1].header("cookie"), Some("sid=abc"));
    assert_eq!(seen[1].header("authorization"), Some("Bearer tok"));
    assert_eq!(seen[1].header("user-agent"), Some("BrowserAgent/99.0"));
    assert_eq!(seen[1].header("accept"), Some("application/octet-stream"));
    assert_eq!(seen[1].header("origin"), Some("https://site.test"));
    assert_eq!(seen[1].header("sec-fetch-mode"), Some("navigate"));
    assert_eq!(
        seen[1].header("referer"),
        Some("https://site.test/download-page")
    );

    // Capture ends refused with reason source.refused.
    let (get_status, got) = harness
        .call(Method::GET, &format!("/captures/{capture_id}"), None, None)
        .await;
    assert_eq!(get_status, 200);
    assert_eq!(got["state"], "refused");
    assert_eq!(got["reason"], REFUSED);

    // Stored in outbox too, exactly once.
    let outbox = stored_events(&harness.pool).await.unwrap();
    let returns: Vec<_> = outbox
        .iter()
        .filter(|e| matches!(&e.event, Event::Module { name, .. } if name == RETURN_EVENT))
        .collect();
    assert_eq!(returns.len(), 1);

    // Same click within 3s gets refused with source.refused (click given back, XDWL-258).
    let (again_status, again) = harness
        .call(Method::POST, "/captures", Some("k-ac1"), Some(&body))
        .await;
    assert_eq!(again_status, 403);
    assert_eq!(again["code"], "capture.refused");
    assert_eq!(again["values"]["reason"], REFUSED);

    harness.stop().await;
}

#[tokio::test]
async fn test_referer_accepted_on_second_try_downloads_file_without_browser_return_ac2() {
    let payload: Vec<u8> = (0_u32..4096).map(|i| (i % 251) as u8).collect();
    let expected = payload.clone();
    let server = TestServer::start(Arc::new(move |req| {
        if req.header("referer") == Some("https://site.test/page") {
            (200, payload.clone())
        } else {
            (403, Vec::new())
        }
    }))
    .await;

    let harness = Harness::start().await;
    let mut rx = harness.api.events.0.subscribe();

    let link = server.url("/photo.bin");
    let body = capture_body(
        &link,
        "photo.bin",
        "https://site.test/page",
        json!([
            {"name": "Cookie", "value": "sid=ok"},
            {"name": "User-Agent", "value": "BrowserAgent/99.0"}
        ]),
    );

    let (status, created) = harness
        .call(Method::POST, "/captures", Some("k-ac2"), Some(&body))
        .await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();

    // Wait for completion without polling GET /captures/{id}.
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match rx.recv().await {
                Ok(Event::Completed { .. }) => return,
                Ok(Event::Module { name, .. }) if name == RETURN_EVENT => {
                    panic!("capture.return must not be published when second try succeeds");
                }
                _ => {}
            }
        }
    })
    .await
    .expect("download did not complete");

    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].header("referer"), None);
    assert_eq!(seen[1].header("referer"), Some("https://site.test/page"));
    assert_eq!(seen[1].header("user-agent"), Some("BrowserAgent/99.0"));

    // File on disk is complete with exact bytes.
    let saved = std::fs::read(harness.dir.path().join("photo.bin")).unwrap();
    assert_eq!(saved, expected);

    // Capture reaches receiving.
    let (get_status, got) = harness
        .call(Method::GET, &format!("/captures/{capture_id}"), None, None)
        .await;
    assert_eq!(get_status, 200);
    assert_eq!(got["state"], "receiving");
    assert_eq!(got["reason"], Value::Null);

    // capture.return is NOT in the outbox.
    let outbox = stored_events(&harness.pool).await.unwrap();
    assert!(
        !outbox
            .iter()
            .any(|e| matches!(&e.event, Event::Module { name, .. } if name == RETURN_EVENT))
    );

    harness.stop().await;
}

#[tokio::test]
async fn test_non_403_failure_does_not_retry() {
    for (http_status, expected_code) in [(404, "source.missing"), (401, "source.sign_in")] {
        let server = TestServer::start(Arc::new(move |_| (http_status, Vec::new()))).await;
        let harness = Harness::start().await;
        let mut rx = harness.api.events.0.subscribe();

        let link = server.url("/gone.bin");
        let body = capture_body(
            &link,
            "gone.bin",
            "https://site.test/page",
            json!([{"name": "User-Agent", "value": "BrowserAgent/99.0"}]),
        );
        let (status, created) = harness
            .call(Method::POST, "/captures", Some("k-non403"), Some(&body))
            .await;
        assert_eq!(status, 201);
        let capture_id = created["id"].as_str().unwrap().to_owned();

        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(Event::Failed { .. }) = rx.recv().await {
                    return;
                }
            }
        })
        .await
        .expect("download did not fail");

        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(server.seen().len(), 1, "must not retry on {http_status}");

        let (_, got) = harness
            .call(Method::GET, &format!("/captures/{capture_id}"), None, None)
            .await;
        assert_eq!(got["state"], "refused");
        assert_eq!(got["reason"], expected_code);

        let outbox = stored_events(&harness.pool).await.unwrap();
        assert!(
            !outbox
                .iter()
                .any(|e| matches!(&e.event, Event::Module { name, .. } if name == RETURN_EVENT))
        );

        harness.stop().await;
    }
}

#[tokio::test]
async fn test_post_capture_with_body_and_browser_referer_retries_with_full_headers() {
    let payload = b"form-result".to_vec();
    let expected = payload.clone();
    let server = TestServer::start(Arc::new(move |req| {
        if req.header("referer") == Some("https://site.test/from-browser") {
            (200, payload.clone())
        } else {
            (403, Vec::new())
        }
    }))
    .await;
    let harness = Harness::start().await;
    let mut rx = harness.api.events.0.subscribe();

    let link = server.url("/submit");
    let body = json!({
        "link": link,
        "method": "POST",
        "page": "https://site.test/page",
        "headers": [
            {"name": "Cookie", "value": "sid=post"},
            {"name": "Referer", "value": "https://site.test/from-browser"},
            {"name": "User-Agent", "value": "BrowserAgent/99.0"}
        ],
        "body_base64": "aGk=",
        "size": null,
        "name": "post.bin",
        "private": false
    });
    let (status, created) = harness
        .call(Method::POST, "/captures", Some("k-post"), Some(&body))
        .await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(Event::Completed { .. }) = rx.recv().await {
                return;
            }
        }
    })
    .await
    .expect("POST retry did not complete");

    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].header("referer"), None);
    assert_eq!(
        seen[1].header("referer"),
        Some("https://site.test/from-browser")
    );
    assert_eq!(
        std::fs::read(harness.dir.path().join("post.bin")).unwrap(),
        expected
    );

    let (_, got) = harness
        .call(Method::GET, &format!("/captures/{capture_id}"), None, None)
        .await;
    assert_eq!(got["state"], "receiving");

    harness.stop().await;
}

// ---------- Edge cases, concurrency races, watcher lifecycle & store resilience ----------

mod support;

use support::{call as fake_call, input as fake_input, world as fake_world};
use xd_feature_capture::app::captures::{drop_capture, look, offer};
use xd_feature_capture::app::fallback::{on_failed, reconcile_waiting};
use xd_feature_capture::domain::input::CaptureInput;

#[tokio::test]
async fn test_retry_refused_by_gate_marks_capture_refused() {
    let world = fake_world().await;
    let body = fake_input("https://a.test/f.zip");
    let (status, created) =
        fake_call(&world, Method::POST, "/captures", Some("k"), Some(&body)).await;
    assert_eq!(status, 201);
    let id = created["id"].as_str().unwrap().to_owned();

    // First download fails with 403, then gate refuses the retry download.
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(REFUSED)));
    *world.fake.refuse.lock().unwrap() = Some(ControlError::Denied {
        code: "gate.denied".into(),
    });

    let (get_status, got) =
        fake_call(&world, Method::GET, &format!("/captures/{id}"), None, None).await;
    assert_eq!(get_status, 200);
    assert_eq!(got["state"], "refused");
    assert_eq!(got["reason"], "gate.denied");
    assert_eq!(got["download_id"], Value::Null);
    assert_eq!(world.fake.count(), 1);
}

#[tokio::test]
async fn test_drop_capture_edge_cases_confirmed_completed_and_missing_download() {
    let world = fake_world().await;
    let body = fake_input("https://a.test/f.zip");

    // 1. Capture already saved as receiving in DB cannot be dropped.
    let (_, one) = fake_call(&world, Method::POST, "/captures", Some("a"), Some(&body)).await;
    let id_one = one["id"].as_str().unwrap().to_owned();
    world.fake.set("dl_1", State::Running, 10, None);
    let (_, got) = fake_call(
        &world,
        Method::GET,
        &format!("/captures/{id_one}"),
        None,
        None,
    )
    .await;
    assert_eq!(got["state"], "receiving");
    let (drop_status, _) = fake_call(
        &world,
        Method::DELETE,
        &format!("/captures/{id_one}"),
        None,
        None,
    )
    .await;
    assert_eq!(drop_status, 409);

    // 2. Capture whose download completed with 0 bytes is confirmed and cannot be dropped.
    let (_, two) = fake_call(&world, Method::POST, "/captures", Some("b"), Some(&body)).await;
    let id_two = two["id"].as_str().unwrap().to_owned();
    world.fake.set("dl_2", State::Completed, 0, None);
    let (drop_status, _) = fake_call(
        &world,
        Method::DELETE,
        &format!("/captures/{id_two}"),
        None,
        None,
    )
    .await;
    assert_eq!(drop_status, 409);

    // 3. Capture whose download vanished from core can still be dropped cleanly.
    let (_, three) = fake_call(&world, Method::POST, "/captures", Some("c"), Some(&body)).await;
    let id_three = three["id"].as_str().unwrap().to_owned();
    *world.fake.gone.lock().unwrap() = true;
    assert!(
        drop_capture(&world.pool, world.api.downloads.as_ref(), &id_three)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn test_missing_or_cleared_or_corrupted_fallback_rows() {
    let world = fake_world().await;

    // 1. Waiting row without a capture_fallback row (e.g. migrated from v1) refuses without retry.
    world
        .pool
        .write(|tx| {
            tx.execute(
                "INSERT INTO capture_item VALUES('cap_legacy', 'k1', 'waiting', 'dl_1', NULL, 0)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    world.fake.added.lock().unwrap().push(Default::default());
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(REFUSED)));
    let (_, got) = fake_call(&world, Method::GET, "/captures/cap_legacy", None, None).await;
    assert_eq!(got["state"], "refused");
    assert_eq!(got["reason"], REFUSED);

    // 2. Waiting row whose retry_json was cleared refuses without retry.
    world
        .pool
        .write(|tx| {
            tx.execute(
                "INSERT INTO capture_fallback(capture_id, tried, retry_json) \
                 VALUES('cap_legacy', '', NULL)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (_, got) = fake_call(&world, Method::GET, "/captures/cap_legacy", None, None).await;
    assert_eq!(got["state"], "refused");
    assert_eq!(got["reason"], REFUSED);

    // 3. Corrupted `tried` value reports store.damaged (500).
    world
        .pool
        .write(|tx| {
            tx.execute(
                "UPDATE capture_fallback SET tried = 'bogus' WHERE capture_id = 'cap_legacy'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, _) = fake_call(&world, Method::GET, "/captures/cap_legacy", None, None).await;
    assert_eq!(status, 500);

    // 4. Corrupted `retry_json` reports store.damaged (500).
    world
        .pool
        .write(|tx| {
            tx.execute(
                "UPDATE capture_fallback SET tried = '', retry_json = '{bad' WHERE capture_id = 'cap_legacy'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, _) = fake_call(&world, Method::GET, "/captures/cap_legacy", None, None).await;
    assert_eq!(status, 500);

    // 5. Corrupted base64 body in `retry_json` reports store.damaged (500).
    let bad_body = json!({
        "link": "https://a.test/f.zip",
        "method": "POST",
        "page": null,
        "headers": [],
        "body": "***not-base64***",
        "options": {},
        "target": {"root": "", "folder": "", "name": null},
        "owner": "local",
        "by": "extension"
    })
    .to_string();
    world
        .pool
        .write(move |tx| {
            tx.execute(
                "UPDATE capture_fallback SET tried = '', retry_json = ?1 WHERE capture_id = 'cap_legacy'",
                rusqlite::params![bad_body],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, _) = fake_call(&world, Method::GET, "/captures/cap_legacy", None, None).await;
    assert_eq!(status, 500);
}

/// Downloads double whose `add` deletes the capture row mid-flight to exercise the drop-during-retry race.
struct DroppingOnRetry {
    pool: Pool,
    capture_id: Mutex<String>,
    removed: Mutex<Vec<String>>,
    next: Mutex<u64>,
}

#[async_trait]
impl Downloads for DroppingOnRetry {
    async fn add(&self, _: New) -> Result<String, ControlError> {
        let count = {
            let mut n = self.next.lock().unwrap();
            *n += 1;
            *n
        };
        let id = format!("dl_{count}");
        if count == 2 {
            let cap = self.capture_id.lock().unwrap().clone();
            self.pool
                .write(move |tx| {
                    tx.execute(
                        "DELETE FROM capture_item WHERE id = ?1",
                        rusqlite::params![cap],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
        }
        Ok(id)
    }
    async fn get(&self, id: &str) -> Option<Snapshot> {
        Some(Snapshot {
            id: id.to_owned(),
            name: "f.bin".into(),
            target: Default::default(),
            request: Default::default(),
            desired: Desired::Running,
            state: State::Failed,
            hold: None,
            paused_by: None,
            done: 0,
            size: None,
            owner: "local".into(),
            by: "extension".into(),
            group: None,
            plan: Default::default(),
            failure: Some(Failure::new(REFUSED)),
            added_at: 0,
            revision: 1,
        })
    }
    async fn remove(
        &self,
        id: &str,
        _: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        self.removed.lock().unwrap().push(id.to_owned());
        Ok(())
    }
    async fn list(&self, _: Query) -> Page {
        Page::default()
    }
    async fn set(&self, _: &str, _: Desired, _: Option<u64>) -> Result<(), ControlError> {
        unreachable!("set unused")
    }
    async fn hold(&self, _: &str, _: Failure) -> Result<(), ControlError> {
        unreachable!("hold unused")
    }
    async fn clear(&self, _: &str, _: &str) -> Result<(), ControlError> {
        unreachable!("clear unused")
    }
    async fn patch(&self, _: &str, _: Patch, _: Option<u64>) -> Result<(), ControlError> {
        unreachable!("patch unused")
    }
}

#[tokio::test]
async fn test_capture_dropped_during_retry_cleans_up_new_download() {
    let dir = TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    xd_feature_capture::prepare(&pool).await.unwrap();
    let downloads = Arc::new(DroppingOnRetry {
        pool: pool.clone(),
        capture_id: Mutex::new(String::new()),
        removed: Mutex::default(),
        next: Mutex::new(0),
    });
    let events = Events(broadcast::channel(8).0);
    let new = serde_json::from_value::<CaptureInput>(fake_input("https://a.test/f.zip"))
        .unwrap()
        .into_new("local")
        .unwrap();
    let made = offer(&pool, downloads.as_ref(), "k", new, 1000)
        .await
        .unwrap();
    *downloads.capture_id.lock().unwrap() = made.id.clone();

    let _ = look(&pool, downloads.as_ref(), &events, &made.id)
        .await
        .unwrap();
    let removed = downloads.removed.lock().unwrap().clone();
    assert!(removed.contains(&"dl_2".to_owned()), "{removed:?}");
}

#[tokio::test]
async fn test_watcher_handles_unrelated_failed_lagged_and_closed_channel() {
    let world = fake_world().await;

    // 1. on_failed for an unrelated download does nothing.
    on_failed(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        "dl_unrelated",
        &Failure::new(REFUSED),
    )
    .await
    .unwrap();

    // 2. Concurrent finish_return contention: two callers race on the same second-attempt 403.
    let body = fake_input("https://a.test/race.zip");
    let (_, created) = fake_call(
        &world,
        Method::POST,
        "/captures",
        Some("k-race"),
        Some(&body),
    )
    .await;
    let cap_id = created["id"].as_str().unwrap().to_owned();
    // Advance to FullHeaders (dl_2).
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(REFUSED)));
    let _ = look(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &cap_id,
    )
    .await
    .unwrap();
    // Mark dl_2 refused and race two `look` calls; capture.return must be stored once.
    world
        .fake
        .set("dl_2", State::Failed, 0, Some(Failure::new(REFUSED)));
    let (a, b) = tokio::join!(
        look(
            &world.pool,
            world.api.downloads.as_ref(),
            &world.api.events,
            &cap_id
        ),
        look(
            &world.pool,
            world.api.downloads.as_ref(),
            &world.api.events,
            &cap_id
        ),
    );
    assert_eq!(
        a.unwrap().unwrap().state,
        xd_feature_capture::domain::capture::State::Refused
    );
    assert_eq!(
        b.unwrap().unwrap().state,
        xd_feature_capture::domain::capture::State::Refused
    );
    let returns: Vec<_> = stored_events(&world.pool)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| matches!(&e.event, Event::Module { name, .. } if name == RETURN_EVENT))
        .collect();
    assert_eq!(returns.len(), 1);

    // 3. Reconcile waiting after broadcast lag, and exit when broadcast sender is dropped.
    let (_, lagged_cap) = fake_call(
        &world,
        Method::POST,
        "/captures",
        Some("k-lag"),
        Some(&body),
    )
    .await;
    let lag_id = lagged_cap["id"].as_str().unwrap().to_owned();
    world
        .fake
        .set("dl_3", State::Failed, 0, Some(Failure::new(REFUSED)));

    let (tx, _) = broadcast::channel::<Event>(1);
    let tiny_events = Events(tx.clone());
    let (stop_tx, stop_rx) = watch::channel(false);
    let watcher = tokio::spawn(watch_fallback(
        world.pool.clone(),
        world.api.downloads.clone(),
        tiny_events,
        Stop(stop_rx),
    ));
    // Give watch time to subscribe, then overflow capacity=1 so RecvError::Lagged fires.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let _ = tx.send(Event::Changed {
        id: "dl_other_1".into(),
        revision: 1,
    });
    let _ = tx.send(Event::Changed {
        id: "dl_other_2".into(),
        revision: 2,
    });
    let _ = tx.send(Event::Changed {
        id: "dl_other_3".into(),
        revision: 3,
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    // Also call reconcile_waiting directly to verify idempotence.
    reconcile_waiting(&world.pool, world.api.downloads.as_ref(), &world.api.events)
        .await
        .unwrap();
    let (_, lag_got) = fake_call(
        &world,
        Method::GET,
        &format!("/captures/{lag_id}"),
        None,
        None,
    )
    .await;
    assert_eq!(lag_got["state"], "waiting");
    assert_eq!(lag_got["download_id"], "dl_4");

    // Dropping the stop sender ends watch cleanly.
    drop(stop_tx);
    tokio::time::timeout(Duration::from_secs(2), watcher)
        .await
        .expect("watcher did not exit when stopped")
        .unwrap();
}
