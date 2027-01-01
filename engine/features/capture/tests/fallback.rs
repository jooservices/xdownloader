//! On HTTP 403 (`source.refused`), the engine tries plain, then full browser headers, then
//! returns the download to the browser with `capture.return`.
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::http::Method;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use xd_api_kit::ApiState;
use xd_core::control::{
    ControlError, Desired, Downloads, Event, Events, Failure, New, Page, Patch, Query, Snapshot,
    State, Stop,
};
use xd_core::files::Removal;
use xd_core::resume::Mark;
use xd_core::source::{Item, Probe};
use xd_core::supervisor::{Keep, Report, Supervisor, Work};
use xd_core::transition::Signal;
use xd_feature_capture::app::challenge::{Challenges, Looker, Never};
use xd_feature_capture::app::fallback::watch as watch_fallback;
use xd_feature_capture::domain::challenge::{EVENT as HUMAN_CHECK_EVENT, HUMAN_CHECK};
use xd_feature_capture::domain::fallback::{
    REFUSED, RETURN_EVENT, Try, after, full_headers, plain_headers, return_event,
};
use xd_net_kit::BROWSER_LIKE_OPTION;
use xd_store_kit::{Pool, stored_events};

/// What the fake work sends for the browser-like way: the real source sends the Chrome profile.
const CHROME_AGENT: &str =
    "User-Agent: Mozilla/5.0 (X11; Linux x86_64) Chrome/142.0.0.0 Safari/537.36\r\n";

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
    body: Vec<u8>,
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
type Header = (&'static str, &'static str);
type Answer = (u16, Vec<Header>, Vec<u8>);
type Answers = Arc<dyn Fn(&Seen) -> Answer + Send + Sync>;

struct TestServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<Seen>>>,
    task: tokio::task::JoinHandle<()>,
}

impl TestServer {
    async fn start(handler: Handler) -> Self {
        Self::start_with_headers(Arc::new(move |seen| {
            let (status, body) = handler(seen);
            (status, Vec::new(), body)
        }))
        .await
    }

    async fn start_with_headers(handler: Answers) -> Self {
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
                    let (status, extra, body) = handler(&req);
                    let extra: String = extra
                        .iter()
                        .map(|(name, value)| format!("{name}: {value}\r\n"))
                        .collect();
                    let reply = format!(
                        "HTTP/1.1 {status} Test\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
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
    let split = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..split]);
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let len = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buf[split + 4..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(len);
    Some(Seen {
        method,
        path,
        headers,
        body,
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

fn format_wire_request(d: &Snapshot, host: &str, path: &str) -> Vec<u8> {
    let mut raw = format!("{} /{path} HTTP/1.1\r\nHost: {host}\r\n", d.request.method);
    let has_ua = d
        .request
        .headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("user-agent"));
    for (k, v) in &d.request.headers {
        raw.push_str(&format!("{k}: {v}\r\n"));
    }
    let like_a_browser = d.request.options.get(BROWSER_LIKE_OPTION) == Some(&json!(true));
    if like_a_browser && !has_ua {
        raw.push_str(CHROME_AGENT);
    } else if !has_ua {
        raw.push_str("User-Agent: xdownloader/0.1.0\r\n");
    }
    let payload = d.request.body.as_deref().unwrap_or_default();
    if !payload.is_empty() {
        raw.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    raw.push_str("Connection: close\r\n\r\n");
    let mut bytes = raw.into_bytes();
    bytes.extend_from_slice(payload);
    bytes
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
        let wire = format_wire_request(d, host, path);
        stream.write_all(&wire).await.unwrap();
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
    /// How often a caller started a download with a plain `set(Running)`.
    starts: Arc<AtomicU32>,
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
        self.supervisor.signal(&id, 0, Signal::Turn).await;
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
    async fn set(&self, id: &str, desired: Desired, _: Option<u64>) -> Result<(), ControlError> {
        let signal = match desired {
            Desired::Running => {
                self.starts.fetch_add(1, Ordering::SeqCst);
                Signal::Start
            }
            Desired::Paused => Signal::Stop,
        };
        self.supervisor.signal(id, 0, signal).await;
        Ok(())
    }
    async fn hold(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
        self.supervisor.signal(id, 0, Signal::Hold(reason)).await;
        Ok(())
    }
    async fn hold_failed(&self, id: &str, reason: Failure) -> Result<(), ControlError> {
        self.supervisor.hold_failed(id, reason).await
    }
    async fn clear(&self, id: &str, _: &str) -> Result<(), ControlError> {
        self.supervisor.signal(id, 0, Signal::Clear).await;
        Ok(())
    }
    /// A new request replaces the old one, clears the hold and the download is tried again.
    async fn patch(&self, id: &str, patch: Patch, _: Option<u64>) -> Result<(), ControlError> {
        let (mut snapshot, mark) = self
            .supervisor
            .forget(id)
            .await
            .ok_or(ControlError::NotFound)?;
        if let Some(request) = patch.request {
            snapshot.request = request;
        }
        snapshot.state = State::Queued;
        snapshot.hold = None;
        snapshot.failure = None;
        self.keep
            .snapshots
            .lock()
            .unwrap()
            .insert(id.to_owned(), snapshot.clone());
        self.supervisor.adopt(snapshot, mark).await;
        self.supervisor.signal(id, 0, Signal::Turn).await;
        Ok(())
    }
}

struct Harness {
    dir: TempDir,
    pool: Pool,
    api: ApiState,
    clock: Arc<AtomicI64>,
    stop: watch::Sender<bool>,
    watcher: tokio::task::JoinHandle<()>,
    challenges: Arc<dyn Challenges>,
    starts: Arc<AtomicU32>,
}

impl Harness {
    async fn start() -> Self {
        Self::start_checking(Arc::new(Never)).await
    }

    async fn start_checking(challenges: Arc<dyn Challenges>) -> Self {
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
        // Like the runtime: a restarted download waits for its turn, so a hold can reach it first.
        let supervisor = Supervisor::by_caller(keep.clone(), work, events.clone());
        let starts = Arc::new(AtomicU32::new(0));
        let downloads: Arc<dyn Downloads> = Arc::new(LiveDownloads {
            keep,
            supervisor,
            next: Mutex::new(0),
            starts: starts.clone(),
        });
        let (stop, stop_rx) = watch::channel(false);
        let watcher = tokio::spawn(watch_fallback(
            pool.clone(),
            downloads.clone(),
            events.clone(),
            Stop(stop_rx),
            challenges.clone(),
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
            clock: Arc::new(AtomicI64::new(10_000)),
            stop,
            watcher,
            challenges,
            starts,
        }
    }

    fn advance(&self, ms: i64) {
        self.clock.fetch_add(ms, Ordering::SeqCst);
    }

    async fn call(
        &self,
        method: Method,
        uri: &str,
        key: Option<&str>,
        body: Option<&Value>,
    ) -> (u16, Value) {
        call_with_clock(
            &self.api,
            &self.clock,
            self.challenges.clone(),
            method,
            uri,
            key,
            body,
        )
        .await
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
async fn test_refused_tries_plain_full_headers_and_browser_like_then_returns_to_browser_ac2() {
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
    let returned = async {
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
    }
    .await;

    assert_eq!(returned.0, 1);
    assert_eq!(returned.1, capture_id);
    assert_eq!(
        returned.2,
        json!({ "link": link, "tried": ["full_headers", "browser_like"] })
    );

    // Ensure no fourth engine request happens.
    tokio::time::sleep(Duration::from_millis(80)).await;

    let seen = server.seen();
    assert_eq!(
        seen.len(),
        3,
        "expected exactly 3 engine requests: {seen:?}"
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

    // 3rd request: the browser-like connection, with the headers of the full try.
    assert_eq!(seen[2].header("cookie"), Some("sid=abc"));
    assert_eq!(seen[2].header("user-agent"), Some("BrowserAgent/99.0"));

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

    // Same click within 3s (controlled clock, independent of wall-clock speed) gets refused
    // with source.refused (click given back, XDWL-258).
    harness.advance(2_999);
    let (again_status, again) = harness
        .call(Method::POST, "/captures", Some("k-ac1"), Some(&body))
        .await;
    assert_eq!(again_status, 403);
    assert_eq!(again["code"], "capture.refused");
    assert_eq!(again["values"]["reason"], REFUSED);
    assert_eq!(server.seen().len(), 3);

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

    let link = server.url("/photo.zip");
    let body = capture_body(
        &link,
        "photo.zip",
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
    async {
        loop {
            match rx.recv().await {
                Ok(Event::Completed { .. }) => return,
                Ok(Event::Module { name, .. }) if name == RETURN_EVENT => {
                    panic!("capture.return must not be published when second try succeeds");
                }
                _ => {}
            }
        }
    }
    .await;

    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].header("referer"), None);
    assert_eq!(seen[1].header("referer"), Some("https://site.test/page"));
    assert_eq!(seen[1].header("user-agent"), Some("BrowserAgent/99.0"));

    // File on disk is complete with exact bytes.
    let saved = std::fs::read(harness.dir.path().join("photo.zip")).unwrap();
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
async fn test_browser_like_connection_downloads_what_the_plain_tries_could_not_ac1() {
    let payload: Vec<u8> = (0_u32..1000).map(|i| (i % 251) as u8).collect();
    let expected = payload.clone();
    let server = TestServer::start(Arc::new(move |req| {
        let agent = req.header("user-agent").unwrap_or_default();
        if agent.contains("Chrome") && !agent.contains("xdownloader") {
            (200, payload.clone())
        } else {
            (403, Vec::new())
        }
    }))
    .await;
    let harness = Harness::start().await;
    let mut rx = harness.api.events.0.subscribe();
    let body = capture_body(
        &server.url("/secret.zip"),
        "secret.zip",
        "https://site.test/p",
        json!([]),
    );

    let (status, created) = harness
        .call(Method::POST, "/captures", Some("k-like"), Some(&body))
        .await;
    assert_eq!(status, 201, "{created}");

    async {
        loop {
            match rx.recv().await {
                Ok(Event::Completed { .. }) => return,
                Ok(Event::Module { name, .. }) if name == RETURN_EVENT => {
                    panic!("capture.return must not be published when the third way succeeds");
                }
                _ => {}
            }
        }
    }
    .await;

    let seen = server.seen();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(seen[0].header("referer"), None);
    assert_eq!(seen[1].header("referer"), Some("https://site.test/p"));
    assert!(seen[2].header("user-agent").unwrap().contains("Chrome"));
    let saved = std::fs::read(harness.dir.path().join("secret.zip")).unwrap();
    assert_eq!(saved, expected);
    let outbox = stored_events(&harness.pool).await.unwrap();
    assert!(
        !outbox
            .iter()
            .any(|e| matches!(&e.event, Event::Module { name, .. } if name == RETURN_EVENT))
    );
    harness.stop().await;
}

#[test]
fn test_return_event_names_the_ways_tried_before_the_browser_ac2() {
    let event = return_event(
        "cap_1",
        "https://a.test/f",
        &[Try::FullHeaders, Try::BrowserLike],
    );
    let Event::Module {
        name,
        version,
        subject,
        data,
    } = event
    else {
        panic!("a module event");
    };
    assert_eq!(
        (name.as_str(), version, subject.as_str()),
        (RETURN_EVENT, 1, "cap_1")
    );
    assert_eq!(
        data,
        json!({ "link": "https://a.test/f", "tried": ["full_headers", "browser_like"] })
    );
    let with_browser = return_event("c", "l", &[Try::FullHeaders, Try::Browser]);
    let Event::Module { data, .. } = with_browser else {
        panic!("a module event");
    };
    assert_eq!(data["tried"], json!(["full_headers"]));
}

#[tokio::test]
async fn test_non_403_failure_does_not_retry() {
    for (http_status, expected_code) in [(404, "source.missing"), (401, "source.sign_in")] {
        let server = TestServer::start(Arc::new(move |_| (http_status, Vec::new()))).await;
        let harness = Harness::start().await;
        let mut rx = harness.api.events.0.subscribe();

        let link = server.url("/gone.zip");
        let body = capture_body(
            &link,
            "gone.zip",
            "https://site.test/page",
            json!([{"name": "User-Agent", "value": "BrowserAgent/99.0"}]),
        );
        let (status, created) = harness
            .call(Method::POST, "/captures", Some("k-non403"), Some(&body))
            .await;
        assert_eq!(status, 201);
        let capture_id = created["id"].as_str().unwrap().to_owned();

        async {
            loop {
                if let Ok(Event::Failed { .. }) = rx.recv().await {
                    return;
                }
            }
        }
        .await;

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
        if req.method == "POST"
            && req.body == b"hi"
            && req.header("referer") == Some("https://site.test/from-browser")
        {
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
        "name": "post.zip",
        "private": false
    });
    let (status, created) = harness
        .call(Method::POST, "/captures", Some("k-post"), Some(&body))
        .await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();

    async {
        loop {
            if let Ok(Event::Completed { .. }) = rx.recv().await {
                return;
            }
        }
    }
    .await;

    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].method, "POST");
    assert_eq!(seen[0].body, b"hi");
    assert_eq!(seen[0].header("referer"), None);
    assert_eq!(seen[1].method, "POST");
    assert_eq!(seen[1].body, b"hi");
    assert_eq!(
        seen[1].header("referer"),
        Some("https://site.test/from-browser")
    );
    assert_eq!(
        std::fs::read(harness.dir.path().join("post.zip")).unwrap(),
        expected
    );

    let (_, got) = harness
        .call(Method::GET, &format!("/captures/{capture_id}"), None, None)
        .await;
    assert_eq!(got["state"], "receiving");

    harness.stop().await;
}

// ---------- Edge cases, concurrency races, watcher lifecycle & store resilience ----------

mod lane;
mod support;

use support::{call as fake_call, input as fake_input, world as fake_world};
use xd_feature_capture::app::captures::{drop_capture, look, offer};
use xd_feature_capture::app::fallback::{on_download, reconcile_waiting};
use xd_feature_capture::domain::input::CaptureInput;

async fn read_capture_row(pool: &Pool, id: &str) -> Option<(String, Option<String>)> {
    let id = id.to_owned();
    pool.read(move |db| {
        use rusqlite::OptionalExtension;
        db.query_row(
            "SELECT state, download_id FROM capture_item WHERE id = ?1",
            rusqlite::params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(Into::into)
    })
    .await
    .unwrap()
}

async fn read_retry_json(pool: &Pool, id: &str) -> Option<String> {
    let id = id.to_owned();
    pool.read(move |db| {
        db.query_row(
            "SELECT retry_json FROM capture_fallback WHERE capture_id = ?1",
            rusqlite::params![id],
            |r| r.get(0),
        )
        .map_err(Into::into)
    })
    .await
    .unwrap()
}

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
                "INSERT INTO capture_fallback(capture_id, tried, pending, retry_json) \
                 VALUES('cap_legacy', '', NULL, NULL)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (_, got) = fake_call(&world, Method::GET, "/captures/cap_legacy", None, None).await;
    assert_eq!(got["state"], "refused");
    assert_eq!(got["reason"], REFUSED);

    // 3. Corrupted `tried`, `pending`, `retry_json`, and base64 body all report 500 (store.damaged).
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
    let corruptions = [
        ("bogus", None, None),
        ("", Some("bogus"), None),
        ("", None, Some("{bad".to_owned())),
        ("", None, Some(bad_body)),
    ];
    for (tried, pending, retry_json) in corruptions {
        let (tried, pending) = (tried.to_owned(), pending.map(str::to_owned));
        world
            .pool
            .write(move |tx| {
                tx.execute(
                    "UPDATE capture_fallback SET tried = ?1, pending = ?2, retry_json = ?3 \
                     WHERE capture_id = 'cap_legacy'",
                    rusqlite::params![tried, pending, retry_json],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let (status, _) = fake_call(&world, Method::GET, "/captures/cap_legacy", None, None).await;
        assert_eq!(status, 500);
    }
}

/// Configurable downloads double for race tests (drop-during-retry, attach-error, conditional delete).
struct RaceDownloads {
    pool: Pool,
    capture_id: Mutex<String>,
    action_on_add_2: Mutex<Option<&'static str>>,
    attach_on_remove_1: Mutex<bool>,
    remove_not_ready: Mutex<bool>,
    paused: Mutex<Vec<String>>,
    removed: Mutex<Vec<String>>,
    next: Mutex<u64>,
}

impl RaceDownloads {
    fn new(pool: Pool) -> Self {
        Self {
            pool,
            capture_id: Mutex::new(String::new()),
            action_on_add_2: Mutex::new(None),
            attach_on_remove_1: Mutex::new(false),
            remove_not_ready: Mutex::new(false),
            paused: Mutex::default(),
            removed: Mutex::default(),
            next: Mutex::new(0),
        }
    }
}

#[async_trait]
impl Downloads for RaceDownloads {
    async fn add(&self, _: New) -> Result<String, ControlError> {
        let count = {
            let mut n = self.next.lock().unwrap();
            *n += 1;
            *n
        };
        let id = format!("dl_{count}");
        if count == 2 {
            let action = *self.action_on_add_2.lock().unwrap();
            let cap = self.capture_id.lock().unwrap().clone();
            match action {
                Some("delete_capture") => {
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
                Some("block_attach") => {
                    self.pool
                        .write(|tx| {
                            tx.execute_batch(
                                "CREATE TRIGGER block_attach BEFORE UPDATE OF download_id \
                                 ON capture_item WHEN NEW.download_id IS NOT NULL \
                                 BEGIN SELECT RAISE(ABORT, 'attach failed'); END",
                            )?;
                            Ok(())
                        })
                        .await
                        .unwrap();
                }
                _ => {}
            }
        }
        Ok(id)
    }

    async fn get(&self, id: &str) -> Option<Snapshot> {
        let state = if id == "dl_1" {
            State::Failed
        } else {
            State::Running
        };
        let failure = (state == State::Failed).then(|| Failure::new(REFUSED));
        Some(Snapshot {
            id: id.to_owned(),
            name: "f.bin".into(),
            target: Default::default(),
            request: Default::default(),
            desired: Desired::Running,
            state,
            hold: None,
            paused_by: None,
            done: 0,
            size: None,
            owner: "local".into(),
            by: "extension".into(),
            group: None,
            plan: Default::default(),
            failure,
            added_at: 0,
            revision: 1,
        })
    }

    async fn set(&self, id: &str, desired: Desired, _: Option<u64>) -> Result<(), ControlError> {
        if desired == Desired::Paused {
            self.paused.lock().unwrap().push(id.to_owned());
        }
        Ok(())
    }

    async fn remove(
        &self,
        id: &str,
        _: Option<Removal>,
        _: Option<u64>,
    ) -> Result<(), ControlError> {
        self.removed.lock().unwrap().push(id.to_owned());
        if id == "dl_1" && *self.attach_on_remove_1.lock().unwrap() {
            *self.attach_on_remove_1.lock().unwrap() = false;
            let cap = self.capture_id.lock().unwrap().clone();
            self.pool
                .write(move |tx| {
                    tx.execute(
                        "UPDATE capture_item SET download_id = 'dl_2' WHERE id = ?1",
                        rusqlite::params![cap],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
        }
        if *self.remove_not_ready.lock().unwrap() {
            return Err(ControlError::Denied {
                code: "engine.not_ready".into(),
            });
        }
        Ok(())
    }

    async fn list(&self, _: Query) -> Page {
        Page::default()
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

async fn setup_race() -> (TempDir, Pool, Arc<RaceDownloads>, Events, String) {
    let dir = TempDir::new().unwrap();
    let pool = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    xd_feature_capture::prepare(&pool).await.unwrap();
    let downloads = Arc::new(RaceDownloads::new(pool.clone()));
    let events = Events(broadcast::channel(8).0);
    let new = serde_json::from_value::<CaptureInput>(fake_input("https://a.test/f.zip"))
        .unwrap()
        .into_new("local")
        .unwrap();
    let made = offer(&pool, downloads.as_ref(), "k", new, 1000)
        .await
        .unwrap();
    *downloads.capture_id.lock().unwrap() = made.id.clone();
    (dir, pool, downloads, events, made.id)
}

#[tokio::test]
async fn test_delete_while_retry_is_in_flight_pauses_new_download_even_when_remove_not_ready() {
    let (_dir, pool, downloads, events, id) = setup_race().await;
    *downloads.action_on_add_2.lock().unwrap() = Some("delete_capture");
    *downloads.remove_not_ready.lock().unwrap() = true;

    let _ = look(&pool, downloads.as_ref(), &events, &Never, &id)
        .await
        .unwrap();
    // Even though runtime `remove` returns engine.not_ready, `set(Paused)` stops the unattached retry.
    assert_eq!(*downloads.paused.lock().unwrap(), vec!["dl_2".to_owned()]);
    assert!(
        downloads
            .removed
            .lock()
            .unwrap()
            .contains(&"dl_2".to_owned())
    );
    assert_eq!(read_capture_row(&pool, &id).await, None);
}

#[tokio::test]
async fn test_drop_capture_re_reads_when_retry_attaches_concurrently() {
    let (_dir, pool, downloads, _events, id) = setup_race().await;
    *downloads.attach_on_remove_1.lock().unwrap() = true;

    let dropped = drop_capture(&pool, downloads.as_ref(), &id).await.unwrap();
    assert!(dropped);
    // Conditional delete saw download_id move from dl_1 to dl_2, re-read, and removed dl_2 too.
    assert_eq!(
        *downloads.removed.lock().unwrap(),
        vec!["dl_1".to_owned(), "dl_2".to_owned()]
    );
    assert_eq!(read_capture_row(&pool, &id).await, None);
}

#[tokio::test]
async fn test_attach_download_error_pauses_retry_and_refuses_capture() {
    let (_dir, pool, downloads, events, id) = setup_race().await;
    *downloads.action_on_add_2.lock().unwrap() = Some("block_attach");
    *downloads.remove_not_ready.lock().unwrap() = true;

    let got = look(&pool, downloads.as_ref(), &events, &Never, &id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        got.state,
        xd_feature_capture::domain::capture::State::Refused
    );
    assert_eq!(got.reason.as_deref(), Some("store.failed"));
    assert_eq!(*downloads.paused.lock().unwrap(), vec!["dl_2".to_owned()]);
    assert_eq!(
        read_capture_row(&pool, &id).await,
        Some(("refused".into(), None))
    );
    assert_eq!(read_retry_json(&pool, &id).await, None);
}

#[tokio::test]
async fn test_403_after_saved_bytes_confirms_receiving_without_retry_or_return() {
    let world = fake_world().await;
    let mut body = fake_input("https://a.test/partial.zip");
    body["headers"] = json!([{"name": "Cookie", "value": "sid=secret"}]);
    let (_, created) = fake_call(
        &world,
        Method::POST,
        "/captures",
        Some("k-bytes"),
        Some(&body),
    )
    .await;
    let id = created["id"].as_str().unwrap().to_owned();

    // Download saved 512 bytes before a later range answered 403.
    world
        .fake
        .set("dl_1", State::Failed, 512, Some(Failure::new(REFUSED)));
    on_download(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
        "dl_1",
    )
    .await
    .unwrap();

    // Capture is confirmed receiving, retry headers (cookies) are cleared, no retry, no capture.return.
    assert_eq!(
        read_capture_row(&world.pool, &id).await,
        Some(("receiving".into(), Some("dl_1".into())))
    );
    assert_eq!(read_retry_json(&world.pool, &id).await, None);
    assert_eq!(world.fake.count(), 1);
    let returns: Vec<_> = stored_events(&world.pool)
        .await
        .unwrap()
        .into_iter()
        .filter(|e| matches!(&e.event, Event::Module { name, .. } if name == RETURN_EVENT))
        .collect();
    assert!(returns.is_empty());
}

#[tokio::test]
async fn test_watcher_clears_retry_cookies_on_completed_and_progress_without_get() {
    let world = fake_world().await;
    let (stop_tx, stop_rx) = watch::channel(false);
    let watcher = tokio::spawn(watch_fallback(
        world.pool.clone(),
        world.api.downloads.clone(),
        world.api.events.clone(),
        Stop(stop_rx),
        Arc::new(Never),
    ));

    let mut body = fake_input("https://a.test/cookie.zip");
    body["headers"] = json!([{"name": "Cookie", "value": "sid=keep-secret"}]);
    let (_, one) = fake_call(&world, Method::POST, "/captures", Some("k-c1"), Some(&body)).await;
    let id_one = one["id"].as_str().unwrap().to_owned();
    assert!(read_retry_json(&world.pool, &id_one).await.is_some());

    // 1. Event::Completed confirms receiving and clears retry_json without any GET.
    world.fake.set("dl_1", State::Completed, 100, None);
    let _ = world
        .api
        .events
        .0
        .send(Event::Completed { id: "dl_1".into() });
    loop {
        if read_retry_json(&world.pool, &id_one).await.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        read_capture_row(&world.pool, &id_one).await,
        Some(("receiving".into(), Some("dl_1".into())))
    );
    assert_eq!(read_retry_json(&world.pool, &id_one).await, None);

    // 2. Event::Changed with saved bytes > 0 also confirms receiving and clears retry_json without GET.
    let (_, two) = fake_call(&world, Method::POST, "/captures", Some("k-c2"), Some(&body)).await;
    let id_two = two["id"].as_str().unwrap().to_owned();
    world.fake.set("dl_2", State::Running, 64, None);
    let _ = world.api.events.0.send(Event::Changed {
        id: "dl_2".into(),
        revision: 2,
    });
    loop {
        if read_retry_json(&world.pool, &id_two).await.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        read_capture_row(&world.pool, &id_two).await,
        Some(("receiving".into(), Some("dl_2".into())))
    );
    assert_eq!(read_retry_json(&world.pool, &id_two).await, None);

    // Non-download events (Removed / Module) are ignored cleanly.
    let _ = world
        .api
        .events
        .0
        .send(Event::Removed { id: "dl_x".into() });

    drop(stop_tx);
    watcher.await.unwrap();
}

#[tokio::test]
async fn test_watcher_recovers_failed_and_pending_captures_on_startup() {
    let world = fake_world().await;
    let body = fake_input("https://a.test/recover.zip");

    // Capture A: failed before restart, watcher never saw Event::Failed.
    let (_, a) = fake_call(
        &world,
        Method::POST,
        "/captures",
        Some("k-rec-a"),
        Some(&body),
    )
    .await;
    let id_a = a["id"].as_str().unwrap().to_owned();
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(REFUSED)));

    // Capture B: crashed between begin_retry and attach_download (pending = 'full_headers').
    let (_, b) = fake_call(
        &world,
        Method::POST,
        "/captures",
        Some("k-rec-b"),
        Some(&body),
    )
    .await;
    let id_b = b["id"].as_str().unwrap().to_owned();
    world
        .fake
        .set("dl_2", State::Failed, 0, Some(Failure::new(REFUSED)));
    let id_b_sql = id_b.clone();
    world
        .pool
        .write(move |tx| {
            tx.execute(
                "UPDATE capture_fallback SET pending = 'full_headers' WHERE capture_id = ?1",
                rusqlite::params![id_b_sql],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    // While pending is set (before restart), look returns waiting without double-retrying.
    let while_pending = look(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
        &id_b,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        while_pending.state,
        xd_feature_capture::domain::capture::State::Waiting
    );
    assert_eq!(while_pending.download_id.as_deref(), Some("dl_2"));

    // Start watcher (simulating restart): must clear stale pending and advance both captures automatically.
    let (stop_tx, stop_rx) = watch::channel(false);
    let watcher = tokio::spawn(watch_fallback(
        world.pool.clone(),
        world.api.downloads.clone(),
        world.api.events.clone(),
        Stop(stop_rx),
        Arc::new(Never),
    ));

    loop {
        let row_a = read_capture_row(&world.pool, &id_a).await;
        let row_b = read_capture_row(&world.pool, &id_b).await;
        if row_a.as_ref().and_then(|r| r.1.as_deref()) != Some("dl_1")
            && row_b.as_ref().and_then(|r| r.1.as_deref()) != Some("dl_2")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let row_a = read_capture_row(&world.pool, &id_a).await.unwrap();
    let row_b = read_capture_row(&world.pool, &id_b).await.unwrap();
    assert_eq!(row_a.0, "waiting");
    assert_eq!(row_b.0, "waiting");
    assert_ne!(row_a.1.as_deref(), Some("dl_1"));
    assert_ne!(row_b.1.as_deref(), Some("dl_2"));
    assert_eq!(world.fake.count(), 4);

    drop(stop_tx);
    watcher.await.unwrap();
}

#[tokio::test]
async fn test_watcher_handles_unrelated_race_lag_recovery_and_stop() {
    let world = fake_world().await;

    // 1. on_download for an unrelated download does nothing.
    on_download(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
        "dl_unrelated",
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
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(REFUSED)));
    let _ = look(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
        &cap_id,
    )
    .await
    .unwrap();
    world
        .fake
        .set("dl_2", State::Failed, 0, Some(Failure::new(REFUSED)));
    let _ = look(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
        &cap_id,
    )
    .await
    .unwrap();
    world
        .fake
        .set("dl_3", State::Failed, 0, Some(Failure::new(REFUSED)));
    let (a, b) = tokio::join!(
        look(
            &world.pool,
            world.api.downloads.as_ref(),
            &world.api.events,
            &Never,
            &cap_id
        ),
        look(
            &world.pool,
            world.api.downloads.as_ref(),
            &world.api.events,
            &Never,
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

    // 3. Prove lag handler itself advances capture before calling reconcile_waiting directly.
    let (_, lagged_cap) = fake_call(
        &world,
        Method::POST,
        "/captures",
        Some("k-lag"),
        Some(&body),
    )
    .await;
    let lag_id = lagged_cap["id"].as_str().unwrap().to_owned();

    let (tx, _) = broadcast::channel::<Event>(1);
    let tiny_events = Events(tx.clone());
    let (stop_tx, stop_rx) = watch::channel(false);
    let watcher = tokio::spawn(watch_fallback(
        world.pool.clone(),
        world.api.downloads.clone(),
        tiny_events,
        Stop(stop_rx),
        Arc::new(Never),
    ));
    // Wait for startup reconcile to finish while dl_4 is still queued.
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(
        read_capture_row(&world.pool, &lag_id).await,
        Some(("waiting".into(), Some("dl_4".into())))
    );

    // Now fail dl_4 and overflow the capacity-1 channel without sending Event::Failed for dl_4.
    world
        .fake
        .set("dl_4", State::Failed, 0, Some(Failure::new(REFUSED)));
    for rev in 1..=4 {
        let _ = tx.send(Event::Removed {
            id: format!("dl_noise_{rev}"),
        });
    }

    // Wait via Pool::read (never GET /captures/{id}) until the lag handler advances dl_4 -> dl_5.
    loop {
        if read_capture_row(&world.pool, &lag_id).await
            == Some(("waiting".into(), Some("dl_5".into())))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        read_capture_row(&world.pool, &lag_id).await,
        Some(("waiting".into(), Some("dl_5".into())))
    );

    // Direct reconciliation afterwards is idempotent.
    reconcile_waiting(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
    )
    .await
    .unwrap();
    assert_eq!(
        read_capture_row(&world.pool, &lag_id).await,
        Some(("waiting".into(), Some("dl_5".into())))
    );

    drop(stop_tx);
    watcher.await.unwrap();
}

async fn call_with_clock(
    api: &ApiState,
    clock: &Arc<AtomicI64>,
    challenges: Arc<dyn Challenges>,
    method: Method,
    uri: &str,
    key: Option<&str>,
    body: Option<&Value>,
) -> (u16, Value) {
    let clock = Arc::clone(clock);
    let routes = xd_feature_capture::http::captures::routes_looking(
        Arc::new(move || clock.load(Ordering::SeqCst)),
        challenges,
    );
    support::call_api(api, routes, method, uri, key, body).await
}

#[tokio::test]
async fn test_repeated_key_follows_controlled_clock_window_ac1() {
    let world = fake_world().await;
    let clock = Arc::new(AtomicI64::new(10_000));
    let body = fake_input("https://a.test/refused.zip");

    let (status, created) = call_with_clock(
        &world.api,
        &clock,
        Arc::new(Never),
        Method::POST,
        "/captures",
        Some("k-clock"),
        Some(&body),
    )
    .await;
    assert_eq!(status, 201);
    let id = created["id"].as_str().unwrap().to_owned();

    // Plain attempt fails 403 -> full headers (dl_2) -> browser-like (dl_3) -> also fails 403 -> refused.
    world
        .fake
        .set("dl_1", State::Failed, 0, Some(Failure::new(REFUSED)));
    let _ = look(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
        &id,
    )
    .await
    .unwrap();
    world
        .fake
        .set("dl_2", State::Failed, 0, Some(Failure::new(REFUSED)));
    let _ = look(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
        &id,
    )
    .await
    .unwrap();
    world
        .fake
        .set("dl_3", State::Failed, 0, Some(Failure::new(REFUSED)));
    let refused = look(
        &world.pool,
        world.api.downloads.as_ref(),
        &world.api.events,
        &Never,
        &id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        refused.state,
        xd_feature_capture::domain::capture::State::Refused
    );

    // Still inside the 3s controlled-clock window: repeated key is refused with source.refused.
    clock.fetch_add(2_999, Ordering::SeqCst);
    let (again_status, again) = call_with_clock(
        &world.api,
        &clock,
        Arc::new(Never),
        Method::POST,
        "/captures",
        Some("k-clock"),
        Some(&body),
    )
    .await;
    assert_eq!(again_status, 403);
    assert_eq!(again["code"], "capture.refused");
    assert_eq!(again["values"]["reason"], REFUSED);

    // Once the controlled clock passes 3s, the same key starts a fresh capture (proves controlled clock).
    clock.fetch_add(2, Ordering::SeqCst);
    let (fresh_status, fresh) = call_with_clock(
        &world.api,
        &clock,
        Arc::new(Never),
        Method::POST,
        "/captures",
        Some("k-clock"),
        Some(&body),
    )
    .await;
    assert_eq!(fresh_status, 201);
    assert_ne!(fresh["id"], id);
}

// ---------- XDWL-305: a site that wants a human check ----------

const CLEARED: &str = "cf_clearance=passed";

/// 403 with `cf-mitigated: challenge` until the request carries the cookie of a passed check.
fn check_until_cookie() -> Answers {
    let payload: Vec<u8> = (0_u32..2048).map(|i| (i % 241) as u8).collect();
    Arc::new(move |seen| match seen.header("cookie") {
        Some(cookie) if cookie.contains(CLEARED) => (200, Vec::new(), payload.clone()),
        _ => (403, vec![("cf-mitigated", "challenge")], Vec::new()),
    })
}

async fn held_for_check(server: &TestServer, harness: &Harness, key: &str) -> (String, String) {
    let mut rx = harness.api.events.0.subscribe();
    let body = capture_body(
        &server.url("/file.zip"),
        "file.zip",
        "https://site.test/p",
        json!([]),
    );
    let (status, created) = harness
        .call(Method::POST, "/captures", Some(key), Some(&body))
        .await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();
    let data = async {
        loop {
            if let Ok(Event::Module { name, data, .. }) = rx.recv().await {
                assert_ne!(name, RETURN_EVENT, "the browser must not get the link back");
                if name == HUMAN_CHECK_EVENT {
                    return data;
                }
            }
        }
    }
    .await;
    (capture_id, data["download_id"].as_str().unwrap().to_owned())
}

async fn state_of(harness: &Harness, id: &str) -> Snapshot {
    harness.api.downloads.get(id).await.expect("download")
}

#[tokio::test]
async fn ac1_check_page_holds_the_download_and_the_new_cookie_completes_it() {
    let server = TestServer::start_with_headers(check_until_cookie()).await;
    let looker = Arc::new(Looker::new(Arc::new(lane::TcpLane::default())));
    let harness = Harness::start_checking(looker).await;

    let (capture_id, download_id) = held_for_check(&server, &harness, "k-human").await;

    let (_, got) = harness
        .call(Method::GET, &format!("/captures/{capture_id}"), None, None)
        .await;
    assert_eq!(got["state"], "receiving");
    assert_eq!(got["reason"], HUMAN_CHECK);
    let held = state_of(&harness, &download_id).await;
    assert_eq!(held.state, State::Held);
    assert_eq!(
        held.hold.map(|hold| hold.code),
        Some(HUMAN_CHECK.to_owned())
    );
    let before = server.seen().len();

    // The person passes the check in a tab; the extension sends the cookies it read.
    let mut request = held.request.clone();
    request
        .headers
        .push(("Cookie".to_owned(), CLEARED.to_owned()));
    harness
        .api
        .downloads
        .patch(
            &download_id,
            Patch {
                request: Some(request),
                ..Patch::default()
            },
            None,
        )
        .await
        .unwrap();

    let done = async {
        loop {
            let now = state_of(&harness, &download_id).await;
            if now.state == State::Completed {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    .await;
    assert_eq!(done.hold, None);
    let file = std::fs::read(harness.dir.path().join(&done.name)).unwrap();
    assert_eq!(file.len(), 2048);
    assert!(server.seen().len() > before);

    harness.stop().await;
}

// XDWL-537: many callers look at the same capture while its download is held for the check. The
// download ends held, once: the revision of a held download does not move any more.
#[tokio::test]
async fn callers_that_look_at_the_same_check_at_once_hold_the_download_once() {
    let server = TestServer::start_with_headers(check_until_cookie()).await;
    let looker = Arc::new(Looker::new(Arc::new(lane::TcpLane::default())));
    let harness = Harness::start_checking(looker).await;
    let mut rx = harness.api.events.0.subscribe();
    let body = capture_body(
        &server.url("/file.zip"),
        "file.zip",
        "https://site.test/p",
        json!([]),
    );
    let (status, created) = harness
        .call(Method::POST, "/captures", Some("k-many"), Some(&body))
        .await;
    assert_eq!(status, 201, "{created}");
    let capture_id = created["id"].as_str().unwrap().to_owned();
    let uri = format!("/captures/{capture_id}");

    async {
        loop {
            let looks = (0..8).map(|_| harness.call(Method::GET, &uri, None, None));
            futures_util::future::join_all(looks).await;
            while let Ok(event) = rx.try_recv() {
                if matches!(&event, Event::Module { name, .. } if name == HUMAN_CHECK_EVENT) {
                    return;
                }
            }
            tokio::task::yield_now().await;
        }
    }
    .await;

    let download_id = harness.call(Method::GET, &uri, None, None).await.1["download_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let settled = state_of(&harness, &download_id).await;
    assert_eq!(settled.state, State::Held);
    assert_eq!(
        settled.hold.as_ref().map(|hold| hold.code.as_str()),
        Some(HUMAN_CHECK)
    );
    for _ in 0..4 {
        let looks = (0..8).map(|_| harness.call(Method::GET, &uri, None, None));
        futures_util::future::join_all(looks).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let after = state_of(&harness, &download_id).await;
    assert_eq!(after.state, State::Held);
    assert_eq!(after.revision, settled.revision, "a hold that is repeated");
    // The restart and the hold are one step of the core: a plain start (which gives the new
    // attempt a turn before the hold, and fails it again on a 403) is never sent.
    assert_eq!(harness.starts.load(Ordering::SeqCst), 0);

    harness.stop().await;
}

#[tokio::test]
async fn ac2_closing_the_check_page_keeps_the_download_held_with_the_code() {
    let server = TestServer::start_with_headers(check_until_cookie()).await;
    let looker = Arc::new(Looker::new(Arc::new(lane::TcpLane::default())));
    let harness = Harness::start_checking(looker).await;

    let (_, download_id) = held_for_check(&server, &harness, "k-closed").await;
    let requests = server.seen().len();

    // The user closes the page without the check: nobody calls the engine.
    tokio::time::sleep(Duration::from_secs(5)).await;

    let held = state_of(&harness, &download_id).await;
    assert_eq!(held.state, State::Held);
    assert_eq!(
        held.hold.map(|hold| hold.code),
        Some(HUMAN_CHECK.to_owned())
    );
    assert_eq!(
        server.seen().len(),
        requests,
        "a held download asks nothing"
    );

    harness.stop().await;
}

#[tokio::test]
async fn a_plain_refusal_with_the_looker_still_goes_back_to_the_browser() {
    let server = TestServer::start(Arc::new(|_| (403, b"Forbidden".to_vec()))).await;
    let looker = Arc::new(Looker::new(Arc::new(lane::TcpLane::default())));
    let harness = Harness::start_checking(looker).await;
    let mut rx = harness.api.events.0.subscribe();
    let body = capture_body(
        &server.url("/f.zip"),
        "f.zip",
        "https://site.test/p",
        json!([]),
    );
    let (status, _) = harness
        .call(Method::POST, "/captures", Some("k-plain"), Some(&body))
        .await;
    assert_eq!(status, 201);
    let returned = async {
        loop {
            if let Ok(Event::Module { name, .. }) = rx.recv().await {
                return name;
            }
        }
    }
    .await;
    assert_eq!(returned, RETURN_EVENT);
    harness.stop().await;
}
