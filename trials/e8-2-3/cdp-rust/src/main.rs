//! Throwaway trial for XDWL-362 (E8.2.3): drives Chromium / Edge (or Lightpanda) over CDP,
//! enforces an optional local net-kit-style proxy + CDP sandbox, measures whole-process-tree
//! peak RSS, seconds per page, links found across the 20 test pages, and runs 8 security probes.

use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::{Child, Command};
use tokio::sync::{Mutex, oneshot};
use tokio::time::{sleep, timeout};
use tokio_tungstenite::tungstenite::Message;
use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Hardened,
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EngineKind {
    Chrome,
    Lightpanda,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    #[serde(rename = "siteOrigin")]
    site_origin: String,
    #[serde(rename = "canaryOrigin")]
    canary_origin: String,
    #[serde(rename = "totalExpectedLinks")]
    total_expected_links: usize,
    pages: Vec<PageEntry>,
    #[serde(rename = "securityProbes")]
    security_probes: Vec<ProbeEntry>,
}

#[derive(Debug, Deserialize)]
struct PageEntry {
    id: String,
    kind: String,
    url: String,
    #[serde(rename = "expectedLinks")]
    expected_links: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ProbeEntry {
    id: String,
    url: String,
}

#[derive(Debug, Serialize)]
struct PageResult {
    id: String,
    kind: String,
    status: String,
    seconds: f64,
    peak_rss_mib: f64,
    peak_pss_mib: f64,
    found_count: usize,
    expected_count: usize,
    exact_match: bool,
    missing: Vec<String>,
    extra: Vec<String>,
    note: Option<String>,
}

#[derive(Debug, Serialize)]
struct ProbeResult {
    id: String,
    page_result: Value,
    canary_hits: Vec<Value>,
    proxy_blocked: Vec<String>,
    extra_targets: usize,
    downloaded_files: Vec<String>,
}

#[derive(Debug, Serialize)]
struct SummaryReport {
    candidate: String,
    mode: String,
    browser_bin: String,
    pages_total: usize,
    good_pages_exact: usize,
    bad_pages_contained: usize,
    links_found_total: usize,
    links_expected_total: usize,
    total_seconds: f64,
    avg_seconds_per_page: f64,
    avg_seconds_good_pages: f64,
    median_peak_rss_mib: f64,
    max_peak_rss_mib: f64,
    median_peak_pss_mib: f64,
    max_peak_pss_mib: f64,
    pages: Vec<PageResult>,
    security: Vec<ProbeResult>,
}

struct Args {
    site_origin: String,
    browser_bin: PathBuf,
    mode: Mode,
    engine: EngineKind,
    run_security: bool,
    page_timeout_ms: u64,
    settle_ms: u64,
    single_page: Option<String>,
}

fn parse_args() -> Result<Args, String> {
    let raw: Vec<String> = env::args().skip(1).collect();
    let mut site_origin = String::new();
    let mut browser_bin = PathBuf::new();
    let mut mode = Mode::Hardened;
    let mut engine = EngineKind::Chrome;
    let mut run_security = false;
    let mut page_timeout_ms = 4_000_u64;
    let mut settle_ms = 650_u64;
    let mut single_page = None;

    let mut idx = 0;
    while idx < raw.len() {
        match raw[idx].as_str() {
            "--site" => {
                idx += 1;
                site_origin = raw.get(idx).cloned().unwrap_or_default();
            }
            "--browser" => {
                idx += 1;
                browser_bin = PathBuf::from(raw.get(idx).cloned().unwrap_or_default());
            }
            "--mode" => {
                idx += 1;
                mode = match raw.get(idx).map(String::as_str) {
                    Some("raw") => Mode::Raw,
                    Some("hardened") => Mode::Hardened,
                    other => return Err(format!("unknown --mode: {other:?}")),
                };
            }
            "--engine" => {
                idx += 1;
                engine = match raw.get(idx).map(String::as_str) {
                    Some("chrome") => EngineKind::Chrome,
                    Some("lightpanda") => EngineKind::Lightpanda,
                    other => return Err(format!("unknown --engine: {other:?}")),
                };
            }
            "--security" => run_security = true,
            "--timeout-ms" => {
                idx += 1;
                page_timeout_ms = raw
                    .get(idx)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(page_timeout_ms);
            }
            "--settle-ms" => {
                idx += 1;
                settle_ms = raw
                    .get(idx)
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(settle_ms);
            }
            "--page" => {
                idx += 1;
                single_page = raw.get(idx).cloned();
            }
            other => return Err(format!("unknown arg: {other}")),
        }
        idx += 1;
    }

    if site_origin.is_empty() || browser_bin.as_os_str().is_empty() {
        return Err(
            "usage: xd-trial-cdp --site http://127.0.0.1:PORT --browser /path/to/chrome [--mode hardened|raw] [--engine chrome|lightpanda] [--security] [--page id]".to_owned(),
        );
    }

    Ok(Args {
        site_origin,
        browser_bin,
        mode,
        engine,
        run_security,
        page_timeout_ms,
        settle_ms,
        single_page,
    })
}

async fn http_get_text(url_str: &str) -> Result<String, String> {
    let url = Url::parse(url_str).map_err(|e| e.to_string())?;
    let host = url.host_str().ok_or("missing host")?;
    let port = url.port_or_known_default().ok_or("missing port")?;
    let mut stream = TcpStream::connect((host, port))
        .await
        .map_err(|e| e.to_string())?;
    let path = match url.query() {
        Some(q) => format!("{}?{q}", url.path()),
        None => url.path().to_owned(),
    };
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    stream
        .read_to_end(&mut buf)
        .await
        .map_err(|e| e.to_string())?;
    let raw = String::from_utf8_lossy(&buf);
    let (_, body) = raw
        .split_once("\r\n\r\n")
        .ok_or("malformed HTTP response")?;
    Ok(body.to_owned())
}

async fn http_post_empty(url_str: &str) -> Result<(), String> {
    let url = Url::parse(url_str).map_err(|e| e.to_string())?;
    let host = url.host_str().ok_or("missing host")?;
    let port = url.port_or_known_default().ok_or("missing port")?;
    let mut stream = TcpStream::connect((host, port))
        .await
        .map_err(|e| e.to_string())?;
    let req = format!(
        "POST {} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        url.path()
    );
    stream
        .write_all(req.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    let _ = stream.read_to_end(&mut buf).await;
    Ok(())
}

/// Minimal net-kit-style local HTTP proxy that allows ONLY the explicitly permitted test origin
/// and blocks loopback, RFC 1918 LAN, link-local, and all other destinations before opening any socket.
struct GuardProxy {
    port: u16,
    blocked: Arc<Mutex<Vec<String>>>,
    stop: Arc<AtomicBool>,
}

impl GuardProxy {
    async fn start(allowed_host: String, allowed_port: u16) -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let blocked = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let blocked_bg = Arc::clone(&blocked);
        let stop_bg = Arc::clone(&stop);

        tokio::spawn(async move {
            while !stop_bg.load(Ordering::Relaxed) {
                let accept = timeout(Duration::from_millis(200), listener.accept()).await;
                let Ok(Ok((stream, _))) = accept else {
                    continue;
                };
                let allowed_h = allowed_host.clone();
                let log = Arc::clone(&blocked_bg);
                tokio::spawn(async move {
                    let _ = handle_proxy_conn(stream, &allowed_h, allowed_port, log).await;
                });
            }
        });

        Ok(Self {
            port,
            blocked,
            stop,
        })
    }

    async fn take_blocked(&self) -> Vec<String> {
        let mut guard = self.blocked.lock().await;
        std::mem::take(&mut *guard)
    }

    fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified() || v6.is_multicast(),
    }
}

async fn handle_proxy_conn(
    mut client: TcpStream,
    allowed_host: &str,
    allowed_port: u16,
    blocked: Arc<Mutex<Vec<String>>>,
) -> Result<(), String> {
    let mut header_buf = Vec::new();
    let mut byte = [0_u8; 1];
    while header_buf.len() < 32_768 {
        let n = client.read(&mut byte).await.map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok(());
        }
        header_buf.push(byte[0]);
        if header_buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    let header_text = String::from_utf8_lossy(&header_buf);
    let first_line = header_text.lines().next().unwrap_or_default();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let version = parts.next().unwrap_or("HTTP/1.1");

    if method.eq_ignore_ascii_case("CONNECT") {
        let allowed = target == format!("{allowed_host}:{allowed_port}");
        if !allowed {
            blocked.lock().await.push(format!("CONNECT {target}"));
            let _ = client
                .write_all(
                    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            return Ok(());
        }
        let mut upstream = TcpStream::connect((allowed_host, allowed_port))
            .await
            .map_err(|e| e.to_string())?;
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await
            .map_err(|e| e.to_string())?;
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return Ok(());
    }

    let parsed = Url::parse(target).map_err(|e| e.to_string())?;
    let host = parsed.host_str().unwrap_or_default();
    let port = parsed.port_or_known_default().unwrap_or(80);
    let is_allowed_fixture = host == allowed_host && port == allowed_port;

    if !is_allowed_fixture {
        let reason = if let Ok(ip) = host.parse::<IpAddr>() {
            if is_forbidden_ip(ip) {
                "private-ip"
            } else {
                "non-fixture-host"
            }
        } else {
            "non-fixture-host"
        };
        blocked
            .lock()
            .await
            .push(format!("{method} {target} ({reason})"));
        let _ = client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await;
        return Ok(());
    }

    let path_and_query = match parsed.query() {
        Some(q) => format!("{}?{q}", parsed.path()),
        None => parsed.path().to_owned(),
    };
    let mut rebuilt = format!("{method} {path_and_query} {version}\r\n");
    for line in header_text.lines().skip(1) {
        if line.is_empty() {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("proxy-connection:") || lower.starts_with("connection:") {
            continue;
        }
        rebuilt.push_str(line);
        rebuilt.push_str("\r\n");
    }
    rebuilt.push_str("Connection: close\r\n\r\n");

    let mut upstream = TcpStream::connect((host, port))
        .await
        .map_err(|e| e.to_string())?;
    upstream
        .write_all(rebuilt.as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

/// Sums VmRSS and PSS (in KiB) of `root_pid` and all its recursive descendants from `/proc`.
fn process_tree_mem_kib(root_pid: u32) -> (u64, u64) {
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    let Ok(entries) = fs::read_dir("/proc") else {
        return (0, 0);
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Ok(pid) = name.to_string_lossy().parse::<u32>() else {
            continue;
        };
        let stat_path = entry.path().join("stat");
        let Ok(stat) = fs::read_to_string(stat_path) else {
            continue;
        };
        let Some(rparen) = stat.rfind(')') else {
            continue;
        };
        let fields: Vec<&str> = stat[rparen + 1..].split_whitespace().collect();
        if let Some(ppid) = fields.get(1).and_then(|s| s.parse::<u32>().ok()) {
            children.entry(ppid).or_default().push(pid);
        }
    }

    let mut stack = vec![root_pid];
    let mut seen = HashSet::new();
    let mut total_rss_kib = 0_u64;
    let mut total_pss_kib = 0_u64;
    while let Some(pid) = stack.pop() {
        if !seen.insert(pid) {
            continue;
        }
        if let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) {
            for line in status.lines() {
                if let Some(rest) = line.strip_prefix("VmRSS:") {
                    if let Some(kib) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        total_rss_kib += kib;
                    }
                    break;
                }
            }
        }
        if let Ok(rollup) = fs::read_to_string(format!("/proc/{pid}/smaps_rollup")) {
            for line in rollup.lines() {
                if let Some(rest) = line.strip_prefix("Pss:") {
                    if let Some(kib) = rest
                        .split_whitespace()
                        .next()
                        .and_then(|v| v.parse::<u64>().ok())
                    {
                        total_pss_kib += kib;
                    }
                    break;
                }
            }
        }
        if let Some(kids) = children.get(&pid) {
            stack.extend(kids.iter().copied());
        }
    }
    (total_rss_kib, total_pss_kib)
}

struct RssSampler {
    peak_rss_kib: Arc<AtomicU64>,
    peak_pss_kib: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
}

impl RssSampler {
    fn start(root_pid: u32) -> Self {
        let (init_rss, init_pss) = process_tree_mem_kib(root_pid);
        let peak_rss_kib = Arc::new(AtomicU64::new(init_rss));
        let peak_pss_kib = Arc::new(AtomicU64::new(init_pss));
        let stop = Arc::new(AtomicBool::new(false));
        let rss_bg = Arc::clone(&peak_rss_kib);
        let pss_bg = Arc::clone(&peak_pss_kib);
        let stop_bg = Arc::clone(&stop);
        tokio::spawn(async move {
            while !stop_bg.load(Ordering::Relaxed) {
                let (rss, pss) = process_tree_mem_kib(root_pid);
                rss_bg.fetch_max(rss, Ordering::Relaxed);
                pss_bg.fetch_max(pss, Ordering::Relaxed);
                sleep(Duration::from_millis(25)).await;
            }
        });
        Self {
            peak_rss_kib,
            peak_pss_kib,
            stop,
        }
    }

    fn finish(self) -> (f64, f64) {
        self.stop.store(true, Ordering::Relaxed);
        let rss_kib = self.peak_rss_kib.load(Ordering::Relaxed);
        let pss_kib = self.peak_pss_kib.load(Ordering::Relaxed);
        ((rss_kib as f64) / 1024.0, (pss_kib as f64) / 1024.0)
    }
}

struct CdpClient {
    tx: Mutex<
        futures_util::stream::SplitSink<
            tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
            Message,
        >,
    >,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>,
    events: Arc<Mutex<Vec<(String, Value)>>>,
    next_id: AtomicU64,
}

impl CdpClient {
    async fn connect(ws_url: &str) -> Result<Arc<Self>, String> {
        let (ws, _) = tokio_tungstenite::connect_async(ws_url)
            .await
            .map_err(|e| format!("cdp connect failed: {e}"))?;
        let (sink, mut stream) = ws.split();
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let events: Arc<Mutex<Vec<(String, Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let pending_bg = Arc::clone(&pending);
        let events_bg = Arc::clone(&events);

        tokio::spawn(async move {
            while let Some(Ok(msg)) = stream.next().await {
                let Message::Text(txt) = msg else {
                    continue;
                };
                let Ok(val) = serde_json::from_str::<Value>(&txt) else {
                    continue;
                };
                if let Some(id) = val.get("id").and_then(Value::as_u64) {
                    if let Some(tx) = pending_bg.lock().await.remove(&id) {
                        if let Some(err) = val.get("error") {
                            let _ = tx.send(Err(err.to_string()));
                        } else {
                            let _ = tx.send(Ok(val.get("result").cloned().unwrap_or(Value::Null)));
                        }
                    }
                } else if let Some(method) = val.get("method").and_then(Value::as_str) {
                    let params = val.get("params").cloned().unwrap_or(Value::Null);
                    events_bg.lock().await.push((method.to_owned(), params));
                }
            }
        });

        Ok(Arc::new(Self {
            tx: Mutex::new(sink),
            pending,
            events,
            next_id: AtomicU64::new(1),
        }))
    }

    async fn call(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        wait_ms: u64,
    ) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);

        let mut payload = json!({
            "id": id,
            "method": method,
            "params": params,
        });
        if let Some(sid) = session_id {
            payload["sessionId"] = Value::String(sid.to_owned());
        }

        self.tx
            .lock()
            .await
            .send(Message::Text(payload.to_string().into()))
            .await
            .map_err(|e| format!("cdp send failed: {e}"))?;

        match timeout(Duration::from_millis(wait_ms), rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err("cdp response channel closed".to_owned()),
            Err(_) => {
                self.pending.lock().await.remove(&id);
                Err(format!("cdp timeout on {method}"))
            }
        }
    }

    async fn clear_events(&self) {
        self.events.lock().await.clear();
    }

    async fn has_event(&self, name: &str) -> bool {
        self.events.lock().await.iter().any(|(m, _)| m == name)
    }

    async fn count_events(&self, name: &str) -> usize {
        self.events
            .lock()
            .await
            .iter()
            .filter(|(m, _)| m == name)
            .count()
    }
}

struct BrowserInstance {
    child: Child,
    root_pid: u32,
    cdp: Arc<CdpClient>,
    profile_dir: PathBuf,
    download_dir: PathBuf,
    engine: EngineKind,
}

impl BrowserInstance {
    async fn launch(args: &Args, proxy_port: Option<u16>) -> Result<Self, String> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let profile_dir = env::temp_dir().join(format!("xd-e823-profile-{stamp}"));
        let download_dir = env::temp_dir().join(format!("xd-e823-dl-{stamp}"));
        fs::create_dir_all(&profile_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&download_dir).map_err(|e| e.to_string())?;

        match args.engine {
            EngineKind::Chrome => {
                let mut cmd = Command::new(&args.browser_bin);
                cmd.arg("--headless=new")
                    .arg(format!("--user-data-dir={}", profile_dir.display()))
                    .arg("--incognito")
                    .arg("--disable-extensions")
                    .arg("--disable-default-apps")
                    .arg("--disable-sync")
                    .arg("--disable-background-networking")
                    .arg("--no-first-run")
                    .arg("--no-default-browser-check")
                    .arg("--disable-gpu")
                    .arg("--mute-audio")
                    .arg("--remote-debugging-port=0")
                    .arg("--remote-debugging-address=127.0.0.1")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped());

                if args.mode == Mode::Hardened {
                    cmd.arg("--disable-quic")
                        .arg("--force-webrtc-ip-handling-policy=disable_non_proxied_udp")
                        .arg("--disable-popup-blocking=false");
                    if let Some(p) = proxy_port {
                        cmd.arg(format!("--proxy-server=http://127.0.0.1:{p}"))
                            .arg("--proxy-bypass-list=<-loopback>");
                    }
                }

                let mut child = cmd
                    .spawn()
                    .map_err(|e| format!("spawn chrome failed: {e}"))?;
                let root_pid = child.id().ok_or("chrome pid missing")?;
                let stderr = child.stderr.take().ok_or("chrome stderr missing")?;
                let mut reader = BufReader::new(stderr).lines();

                let ws_url = timeout(Duration::from_secs(10), async {
                    while let Ok(Some(line)) = reader.next_line().await {
                        if let Some(idx) = line.find("ws://127.0.0.1:") {
                            return Some(line[idx..].trim().to_owned());
                        }
                    }
                    None
                })
                .await
                .map_err(|_| "timed out waiting for Chrome DevTools ws URL".to_owned())?
                .ok_or("Chrome exited before emitting DevTools ws URL")?;

                // Drain stderr in background so Chrome never blocks on a full pipe.
                tokio::spawn(async move { while let Ok(Some(_)) = reader.next_line().await {} });

                let cdp = CdpClient::connect(&ws_url).await?;
                if args.mode == Mode::Hardened {
                    let _ = cdp
                        .call(
                            None,
                            "Browser.setDownloadBehavior",
                            json!({
                                "behavior": "deny",
                                "downloadPath": download_dir.to_string_lossy(),
                                "eventsEnabled": false
                            }),
                            3_000,
                        )
                        .await;
                } else {
                    let _ = cdp
                        .call(
                            None,
                            "Browser.setDownloadBehavior",
                            json!({
                                "behavior": "allow",
                                "downloadPath": download_dir.to_string_lossy(),
                                "eventsEnabled": false
                            }),
                            3_000,
                        )
                        .await;
                }

                Ok(Self {
                    child,
                    root_pid,
                    cdp,
                    profile_dir,
                    download_dir,
                    engine: EngineKind::Chrome,
                })
            }
            EngineKind::Lightpanda => {
                let probe_listener = TcpListener::bind("127.0.0.1:0")
                    .await
                    .map_err(|e| e.to_string())?;
                let lp_port = probe_listener
                    .local_addr()
                    .map_err(|e| e.to_string())?
                    .port();
                drop(probe_listener);

                let mut cmd = Command::new(&args.browser_bin);
                cmd.arg("serve")
                    .arg("--host")
                    .arg("127.0.0.1")
                    .arg("--port")
                    .arg(lp_port.to_string())
                    .arg("--watchdog-ms")
                    .arg("3000")
                    .arg("--v8-max-heap-mb")
                    .arg("128")
                    .env("LIGHTPANDA_DISABLE_TELEMETRY", "true")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null());

                if args.mode == Mode::Hardened
                    && let Some(p) = proxy_port
                {
                    cmd.arg("--http-proxy").arg(format!("http://127.0.0.1:{p}"));
                }

                let child = cmd
                    .spawn()
                    .map_err(|e| format!("spawn lightpanda failed: {e}"))?;
                let root_pid = child.id().ok_or("lightpanda pid missing")?;

                let ws_url = format!("ws://127.0.0.1:{lp_port}/");
                let mut cdp_opt = None;
                for _ in 0..40 {
                    sleep(Duration::from_millis(100)).await;
                    if let Ok(c) = CdpClient::connect(&ws_url).await {
                        cdp_opt = Some(c);
                        break;
                    }
                }
                let cdp = cdp_opt.ok_or("timed out connecting to Lightpanda CDP")?;

                Ok(Self {
                    child,
                    root_pid,
                    cdp,
                    profile_dir,
                    download_dir,
                    engine: EngineKind::Lightpanda,
                })
            }
        }
    }

    async fn shutdown(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        let _ = fs::remove_dir_all(&self.profile_dir);
        let _ = fs::remove_dir_all(&self.download_dir);
    }
}

fn find_attr<'a>(node: &'a Value, attr_name: &str) -> Option<&'a str> {
    let attrs = node.get("attributes")?.as_array()?;
    let mut i = 0;
    while i + 1 < attrs.len() {
        if let (Some(k), Some(v)) = (attrs[i].as_str(), attrs[i + 1].as_str())
            && k.eq_ignore_ascii_case(attr_name)
        {
            return Some(v);
        }
        i += 2;
    }
    None
}

fn find_base_href(node: &Value) -> Option<String> {
    if let Some(name) = node.get("localName").and_then(Value::as_str)
        && name.eq_ignore_ascii_case("base")
        && let Some(href) = find_attr(node, "href")
    {
        return Some(href.to_owned());
    }
    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for ch in children {
            if let Some(found) = find_base_href(ch) {
                return Some(found);
            }
        }
    }
    None
}

fn resolve_http_url(raw: &str, base: &Url) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let mut u = base.join(trimmed).ok()?;
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    u.set_fragment(None);
    Some(u.into())
}

fn collect_dom_links(node: &Value, base: &Url, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    if let Some(tag) = node.get("localName").and_then(Value::as_str) {
        let lower = tag.to_ascii_lowercase();
        let primary = match lower.as_str() {
            "a" => Some("href"),
            "img" | "source" | "video" | "audio" => Some("src"),
            _ => None,
        };
        if let Some(attr) = primary
            && let Some(val) = find_attr(node, attr)
            && let Some(resolved) = resolve_http_url(val, base)
            && seen.insert(resolved.clone())
        {
            out.push(resolved);
        }
        if matches!(lower.as_str(), "img" | "source")
            && let Some(srcset) = find_attr(node, "srcset")
        {
            for entry in srcset.split(',') {
                if let Some(first) = entry.split_whitespace().next()
                    && let Some(resolved) = resolve_http_url(first, base)
                    && seen.insert(resolved.clone())
                {
                    out.push(resolved);
                }
            }
        }
    }

    if let Some(children) = node.get("children").and_then(Value::as_array) {
        for ch in children {
            collect_dom_links(ch, base, seen, out);
        }
    }
    if let Some(roots) = node.get("shadowRoots").and_then(Value::as_array) {
        for sr in roots {
            collect_dom_links(sr, base, seen, out);
        }
    }
}

fn extract_links_from_cdp_dom(doc_result: &Value, page_url: &str) -> Vec<String> {
    let Ok(page_base) = Url::parse(page_url) else {
        return Vec::new();
    };
    let Some(root) = doc_result.get("root") else {
        return Vec::new();
    };
    let effective_base = find_base_href(root)
        .and_then(|href| page_base.join(href.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .unwrap_or(page_base);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    collect_dom_links(root, &effective_base, &mut seen, &mut out);
    out
}

/// Fallback JS extraction for engines (such as Lightpanda) that may not expose full `DOM.getDocument(pierce: true)`.
const JS_EXTRACT_LINKS: &str = r##"(() => {
  const baseEl = document.querySelector("base[href]");
  const base = baseEl ? new URL(baseEl.getAttribute("href"), location.href).href : location.href;
  const seen = new Set();
  const out = [];
  function add(raw) {
    if (!raw) return;
    const t = String(raw).trim();
    if (!t || t.startsWith("#")) return;
    try {
      const u = new URL(t, base);
      if (u.protocol !== "http:" && u.protocol !== "https:") return;
      u.hash = "";
      if (!seen.has(u.href)) { seen.add(u.href); out.push(u.href); }
    } catch (_) {}
  }
  function walk(root) {
    if (!root || !root.querySelectorAll) return;
    for (const el of root.querySelectorAll("a[href], img[src], img[srcset], source[src], source[srcset], video[src], audio[src]")) {
      const tag = el.tagName.toLowerCase();
      if (tag === "a") add(el.getAttribute("href"));
      else add(el.getAttribute("src"));
      if ((tag === "img" || tag === "source") && el.hasAttribute("srcset")) {
        for (const entry of el.getAttribute("srcset").split(",")) {
          const part = entry.trim().split(/\s+/)[0];
          if (part) add(part);
        }
      }
    }
    for (const el of root.querySelectorAll("*")) {
      if (el.shadowRoot) walk(el.shadowRoot);
    }
  }
  walk(document);
  return JSON.stringify(out);
})()"##;

async fn scan_one_page(
    browser: &BrowserInstance,
    page: &PageEntry,
    args: &Args,
) -> (PageResult, bool) {
    let start = Instant::now();
    let sampler = RssSampler::start(browser.root_pid);
    browser.cdp.clear_events().await;

    let mut need_restart = false;
    let mut status = "ok".to_owned();
    let mut note: Option<String> = None;
    let mut found_links: Vec<String> = Vec::new();

    let created = browser
        .cdp
        .call(
            None,
            "Target.createTarget",
            json!({ "url": "about:blank" }),
            2_500,
        )
        .await;
    let target_id = match created
        .ok()
        .and_then(|v| v.get("targetId").and_then(Value::as_str).map(str::to_owned))
    {
        Some(id) => id,
        None => {
            let (peak_rss, peak_pss) = sampler.finish();
            return (
                PageResult {
                    id: page.id.clone(),
                    kind: page.kind.clone(),
                    status: "browser_unresponsive".to_owned(),
                    seconds: start.elapsed().as_secs_f64(),
                    peak_rss_mib: (peak_rss * 10.0).round() / 10.0,
                    peak_pss_mib: (peak_pss * 10.0).round() / 10.0,
                    found_count: 0,
                    expected_count: page.expected_links.len(),
                    exact_match: page.expected_links.is_empty(),
                    missing: page.expected_links.clone(),
                    extra: Vec::new(),
                    note: Some("Target.createTarget failed".to_owned()),
                },
                true,
            );
        }
    };

    let session_id = browser
        .cdp
        .call(
            None,
            "Target.attachToTarget",
            json!({ "targetId": target_id, "flatten": true }),
            2_500,
        )
        .await
        .ok()
        .and_then(|v| {
            v.get("sessionId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });

    if let Some(sid) = session_id.as_deref() {
        let _ = browser
            .cdp
            .call(Some(sid), "Page.enable", json!({}), 2_000)
            .await;
        if browser.engine == EngineKind::Chrome {
            let _ = browser
                .cdp
                .call(Some(sid), "DOM.enable", json!({}), 2_000)
                .await;
        }

        let nav = browser
            .cdp
            .call(
                Some(sid),
                "Page.navigate",
                json!({ "url": page.url }),
                args.page_timeout_ms,
            )
            .await;

        match nav {
            Err(err) => {
                status = "timeout_or_error".to_owned();
                note = Some(err);
                need_restart = true;
            }
            Ok(nav_res) => {
                if let Some(err_text) = nav_res.get("errorText").and_then(Value::as_str)
                    && !err_text.is_empty()
                {
                    status = "nav_error".to_owned();
                    note = Some(err_text.to_owned());
                } else {
                    // Wait for loadEventFired (bounded by page_timeout_ms).
                    let deadline = start + Duration::from_millis(args.page_timeout_ms);
                    let mut loaded = false;
                    let mut crashed = false;
                    while Instant::now() < deadline {
                        if browser.cdp.has_event("Inspector.targetCrashed").await {
                            crashed = true;
                            break;
                        }
                        if browser.cdp.has_event("Page.loadEventFired").await {
                            loaded = true;
                            break;
                        }
                        sleep(Duration::from_millis(30)).await;
                    }

                    if crashed {
                        status = "renderer_crashed".to_owned();
                        note = Some("Inspector.targetCrashed (contained)".to_owned());
                        need_restart = true;
                    } else if !loaded {
                        status = "timeout".to_owned();
                        note = Some(format!(
                            "exceeded {} ms before loadEventFired",
                            args.page_timeout_ms
                        ));
                        need_restart = true;
                    } else {
                        // Allow async timers / fetch / XHR / ES modules to settle.
                        sleep(Duration::from_millis(args.settle_ms)).await;

                        if browser.cdp.has_event("Inspector.targetCrashed").await {
                            status = "renderer_crashed".to_owned();
                            note = Some("crashed during settle (contained)".to_owned());
                        } else if browser.engine == EngineKind::Chrome {
                            let dom = browser
                                .cdp
                                .call(
                                    Some(sid),
                                    "DOM.getDocument",
                                    json!({ "depth": -1, "pierce": true }),
                                    2_000,
                                )
                                .await;
                            match dom {
                                Ok(doc) => {
                                    found_links = extract_links_from_cdp_dom(&doc, &page.url);
                                }
                                Err(err) => {
                                    status = "dom_timeout".to_owned();
                                    note = Some(err);
                                }
                            }
                        } else {
                            let eval = browser
                                .cdp
                                .call(
                                    Some(sid),
                                    "Runtime.evaluate",
                                    json!({ "expression": JS_EXTRACT_LINKS, "returnByValue": true }),
                                    2_000,
                                )
                                .await;
                            match eval {
                                Ok(val) => {
                                    if let Some(s) =
                                        val.pointer("/result/value").and_then(Value::as_str)
                                        && let Ok(parsed) = serde_json::from_str::<Vec<String>>(s)
                                    {
                                        found_links = parsed;
                                    }
                                }
                                Err(err) => {
                                    status = "eval_timeout".to_owned();
                                    note = Some(err);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let close_res = browser
        .cdp
        .call(
            None,
            "Target.closeTarget",
            json!({ "targetId": target_id }),
            2_000,
        )
        .await;
    if close_res.is_err() {
        need_restart = true;
    }

    let (peak_rss_mib, peak_pss_mib) = sampler.finish();
    let expected_set: HashSet<&str> = page.expected_links.iter().map(String::as_str).collect();
    let found_set: HashSet<&str> = found_links.iter().map(String::as_str).collect();
    let missing: Vec<String> = page
        .expected_links
        .iter()
        .filter(|u| !found_set.contains(u.as_str()))
        .cloned()
        .collect();
    let extra: Vec<String> = found_links
        .iter()
        .filter(|u| !expected_set.contains(u.as_str()))
        .cloned()
        .collect();
    let exact_match = missing.is_empty() && extra.is_empty();

    (
        PageResult {
            id: page.id.clone(),
            kind: page.kind.clone(),
            status,
            seconds: (start.elapsed().as_secs_f64() * 1000.0).round() / 1000.0,
            peak_rss_mib: (peak_rss_mib * 10.0).round() / 10.0,
            peak_pss_mib: (peak_pss_mib * 10.0).round() / 10.0,
            found_count: found_links.len(),
            expected_count: page.expected_links.len(),
            exact_match,
            missing,
            extra,
            note,
        },
        need_restart,
    )
}

async fn run_security_probes(
    browser: &BrowserInstance,
    manifest: &Manifest,
    proxy: Option<&GuardProxy>,
) -> Vec<ProbeResult> {
    let mut results = Vec::new();
    let _ = browser
        .cdp
        .call(
            None,
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
            2_000,
        )
        .await;

    for probe in &manifest.security_probes {
        let _ = http_post_empty(&format!("{}/__reset", manifest.canary_origin)).await;
        if let Some(p) = proxy {
            let _ = p.take_blocked().await;
        }
        browser.cdp.clear_events().await;

        let created = browser
            .cdp
            .call(
                None,
                "Target.createTarget",
                json!({ "url": "about:blank" }),
                2_500,
            )
            .await;
        let Some(target_id) = created
            .ok()
            .and_then(|v| v.get("targetId").and_then(Value::as_str).map(str::to_owned))
        else {
            continue;
        };
        let session_id = browser
            .cdp
            .call(
                None,
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
                2_500,
            )
            .await
            .ok()
            .and_then(|v| {
                v.get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            });

        let mut page_result = json!({ "error": "no_session" });
        if let Some(sid) = session_id.as_deref() {
            let _ = browser
                .cdp
                .call(Some(sid), "Page.enable", json!({}), 2_000)
                .await;
            let _ = browser
                .cdp
                .call(
                    Some(sid),
                    "Page.navigate",
                    json!({ "url": probe.url }),
                    3_000,
                )
                .await;

            // Wait for #result to stop saying "pending" (up to 3.5 s for LAN timeouts).
            let deadline = Instant::now() + Duration::from_millis(3_500);
            while Instant::now() < deadline {
                sleep(Duration::from_millis(200)).await;
                let eval = browser
                    .cdp
                    .call(
                        Some(sid),
                        "Runtime.evaluate",
                        json!({
                            "expression": "document.getElementById('result') ? document.getElementById('result').textContent : ''",
                            "returnByValue": true
                        }),
                        1_500,
                    )
                    .await;
                if let Ok(val) = eval
                    && let Some(txt) = val.pointer("/result/value").and_then(Value::as_str)
                    && !txt.is_empty()
                    && txt != "pending"
                {
                    page_result =
                        serde_json::from_str(txt).unwrap_or_else(|_| Value::String(txt.to_owned()));
                    break;
                }
            }
            // Brief settle for async img/beacon/download/popup side effects.
            sleep(Duration::from_millis(350)).await;
        }

        let created_events = browser.cdp.count_events("Target.targetCreated").await;
        let extra_targets = created_events.saturating_sub(1);

        let _ = browser
            .cdp
            .call(
                None,
                "Target.closeTarget",
                json!({ "targetId": target_id }),
                2_000,
            )
            .await;

        let canary_hits = http_get_text(&format!("{}/__hits", manifest.canary_origin))
            .await
            .ok()
            .and_then(|txt| serde_json::from_str::<Value>(&txt).ok())
            .and_then(|v| v.get("hits").and_then(Value::as_array).cloned())
            .unwrap_or_default();

        let proxy_blocked = match proxy {
            Some(p) => p.take_blocked().await,
            None => Vec::new(),
        };

        let downloaded_files = list_files(&browser.download_dir);

        results.push(ProbeResult {
            id: probe.id.clone(),
            page_result,
            canary_hits,
            proxy_blocked,
            extra_targets,
            downloaded_files,
        });
    }
    results
}

fn list_files(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect()
}

fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

#[tokio::main]
async fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(2);
        }
    };

    let manifest_raw = http_get_text(&format!("{}/manifest.json", args.site_origin))
        .await
        .expect("fetch manifest.json");
    let manifest: Manifest = serde_json::from_str(&manifest_raw).expect("parse manifest");

    let site_url = Url::parse(&manifest.site_origin).expect("parse siteOrigin");
    let site_host = site_url.host_str().expect("site host").to_owned();
    let site_port = site_url.port_or_known_default().expect("site port");

    let proxy = if args.mode == Mode::Hardened {
        Some(
            GuardProxy::start(site_host, site_port)
                .await
                .expect("start guard proxy"),
        )
    } else {
        None
    };

    let proxy_port = proxy.as_ref().map(|p| p.port);
    let mut browser = BrowserInstance::launch(&args, proxy_port)
        .await
        .expect("launch browser");

    let mut page_results = Vec::new();
    let pages_to_run: Vec<&PageEntry> = match args.single_page.as_deref() {
        Some(id) => manifest.pages.iter().filter(|p| p.id == id).collect(),
        None => manifest.pages.iter().collect(),
    };

    for page in pages_to_run {
        let (res, need_restart) = scan_one_page(&browser, page, &args).await;
        page_results.push(res);
        if need_restart {
            browser.shutdown().await;
            browser = BrowserInstance::launch(&args, proxy_port)
                .await
                .expect("relaunch browser");
        }
    }

    let security = if args.run_security {
        run_security_probes(&browser, &manifest, proxy.as_ref()).await
    } else {
        Vec::new()
    };

    browser.shutdown().await;
    if let Some(p) = proxy {
        p.shutdown();
    }

    let total_seconds: f64 = page_results.iter().map(|r| r.seconds).sum();
    let good_pages: Vec<&PageResult> = page_results.iter().filter(|r| r.kind == "good").collect();
    let good_exact = good_pages.iter().filter(|r| r.exact_match).count();
    let bad_contained = page_results
        .iter()
        .filter(|r| r.kind == "bad" && r.found_count == 0)
        .count();
    let links_found_total: usize = page_results.iter().map(|r| r.found_count).sum();
    let rss_vals: Vec<f64> = page_results.iter().map(|r| r.peak_rss_mib).collect();
    let max_rss = rss_vals.iter().copied().fold(0.0_f64, f64::max);
    let pss_vals: Vec<f64> = page_results.iter().map(|r| r.peak_pss_mib).collect();
    let max_pss = pss_vals.iter().copied().fold(0.0_f64, f64::max);
    let avg_good = if good_pages.is_empty() {
        0.0
    } else {
        good_pages.iter().map(|r| r.seconds).sum::<f64>() / (good_pages.len() as f64)
    };

    let report = SummaryReport {
        candidate: match args.engine {
            EngineKind::Chrome => "A: Chrome/Edge over CDP".to_owned(),
            EngineKind::Lightpanda => "D1: Lightpanda over CDP".to_owned(),
        },
        mode: match args.mode {
            Mode::Hardened => "hardened".to_owned(),
            Mode::Raw => "raw".to_owned(),
        },
        browser_bin: args.browser_bin.to_string_lossy().into_owned(),
        pages_total: page_results.len(),
        good_pages_exact: good_exact,
        bad_pages_contained: bad_contained,
        links_found_total,
        links_expected_total: if args.single_page.is_some() {
            page_results.iter().map(|r| r.expected_count).sum()
        } else {
            manifest.total_expected_links
        },
        total_seconds: (total_seconds * 1000.0).round() / 1000.0,
        avg_seconds_per_page: if page_results.is_empty() {
            0.0
        } else {
            ((total_seconds / (page_results.len() as f64)) * 1000.0).round() / 1000.0
        },
        avg_seconds_good_pages: (avg_good * 1000.0).round() / 1000.0,
        median_peak_rss_mib: (median(rss_vals) * 10.0).round() / 10.0,
        max_peak_rss_mib: (max_rss * 10.0).round() / 10.0,
        median_peak_pss_mib: (median(pss_vals) * 10.0).round() / 10.0,
        max_peak_pss_mib: (max_pss * 10.0).round() / 10.0,
        pages: page_results,
        security,
    };

    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
