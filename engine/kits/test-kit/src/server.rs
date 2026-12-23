//! A small HTTP server that runs inside the test process and misbehaves on command.
//!
//! Files are made from a seed, so every byte is known. Each path has a script of
//! [`Act`]s: one act per request, the last one repeats. Time is the clock of tokio,
//! so a test with a paused clock can move it with `tokio::time::advance`.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io;
use std::ops::Range;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// What the server does with one request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Answer 200, or 206 when the request has a range.
    Serve,
    /// Answer with this status and no body.
    Status(u16),
    /// Answer with this status and a `Retry-After` header.
    RetryAfter { status: u16, seconds: u64 },
    /// Answer 302 to this location.
    Redirect(String),
    /// Answer 200 with the whole file even when the request has a range.
    IgnoreRange,
    /// Answer 200 with an HTML page instead of the file.
    HtmlPage,
    /// Serve until this much test time has passed since the script was set, then answer 403.
    ExpireAfter(Duration),
    /// Change the bytes of the file, then serve it.
    ChangeFile,
    /// Promise the whole body, send this many bytes and close the connection.
    CutAfter(u64),
}

/// One request the server has received.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeenRequest {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    /// The `Range` header as a half open range; an open end is the end of the file.
    pub range: Option<Range<u64>>,
}

/// The server. It stops when the value is dropped.
pub struct FakeServer {
    pub url: String,
    pub requests: Arc<Mutex<Vec<SeenRequest>>>,
    shared: Arc<Shared>,
    task: JoinHandle<Infallible>,
}

struct Shared {
    seed: u64,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    paths: Mutex<HashMap<String, Entry>>,
}

struct Entry {
    length: Option<u64>,
    version: u64,
    acts: Vec<Act>,
    next: usize,
    scripted_at: Instant,
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    cut: Option<u64>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn byte_at(seed: u64, version: u64, index: u64) -> u8 {
    let mut z = seed
        .wrapping_add(version.wrapping_mul(0xD6E8_FEB8_6659_FD93))
        .wrapping_add(index.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)).to_le_bytes()[0]
}

fn content(seed: u64, version: u64, length: u64) -> Vec<u8> {
    (0..length).map(|i| byte_at(seed, version, i)).collect()
}

impl Entry {
    fn new(length: Option<u64>) -> Self {
        Self {
            length,
            version: 0,
            acts: Vec::new(),
            next: 0,
            scripted_at: Instant::now(),
        }
    }

    /// The act for this request: the next one of the script, the last one when it has run out.
    fn take_act(&mut self) -> Act {
        let act = self
            .acts
            .get(self.next)
            .or(self.acts.last())
            .cloned()
            .unwrap_or(Act::Serve);
        self.next += 1;
        act
    }
}

impl FakeServer {
    /// Listen on 127.0.0.1 with a free port. Files made by this server come from `seed`.
    ///
    /// # Panics
    /// When the machine cannot open a local socket.
    pub async fn start(seed: u64) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind 127.0.0.1");
        let port = listener.local_addr().expect("local address").port();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let shared = Arc::new(Shared {
            seed,
            requests: Arc::clone(&requests),
            paths: Mutex::new(HashMap::new()),
        });
        let task = tokio::spawn(accept_loop(listener, Arc::clone(&shared)));
        Self {
            url: format!("http://127.0.0.1:{port}"),
            requests,
            shared,
            task,
        }
    }

    /// Make a file of `bytes` bytes at `path`; returns the SHA-256 of its content.
    pub fn file(&self, path: &str, bytes: u64) -> [u8; 32] {
        lock(&self.shared.paths)
            .entry(path.to_owned())
            .or_insert_with(|| Entry::new(None))
            .length = Some(bytes);
        Sha256::digest(content(self.shared.seed, 0, bytes)).into()
    }

    /// Set the acts of `path`; the first request gets the first act.
    pub fn script(&self, path: &str, acts: Vec<Act>) {
        let mut paths = lock(&self.shared.paths);
        let entry = paths
            .entry(path.to_owned())
            .or_insert_with(|| Entry::new(None));
        entry.acts = acts;
        entry.next = 0;
        entry.scripted_at = Instant::now();
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept_loop(listener: TcpListener, shared: Arc<Shared>) -> Infallible {
    loop {
        let (stream, _) = listener.accept().await.expect("accept a connection");
        tokio::spawn(connection(stream, Arc::clone(&shared)));
    }
}

async fn connection(mut stream: TcpStream, shared: Arc<Shared>) {
    // A client that leaves early is not an error of the test.
    let _ = answer_one(&mut stream, &shared).await;
}

async fn answer_one(stream: &mut TcpStream, shared: &Shared) -> io::Result<()> {
    let head = read_head(stream).await?;
    let request = parse_head(&head);
    let reply = decide(shared, request);
    write_reply(stream, &reply).await
}

async fn read_head(stream: &mut TcpStream) -> io::Result<String> {
    let mut head = Vec::new();
    let mut chunk = [0_u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.extend_from_slice(&chunk[..read]);
    }
    Ok(String::from_utf8_lossy(&head).into_owned())
}

fn parse_head(head: &str) -> SeenRequest {
    let mut lines = head.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let method = first.next().unwrap_or_default().to_owned();
    let path = first.next().unwrap_or_default().to_owned();
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    SeenRequest {
        method,
        path,
        headers,
        range: None,
    }
}

/// Parse `bytes=a-b` or `bytes=a-` into a half open range; `None` for any other form.
fn parse_range(value: &str, length: Option<u64>) -> Option<Range<u64>> {
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    let start = start.parse::<u64>().ok()?;
    let end = match end.parse::<u64>() {
        Ok(last) => last.saturating_add(1),
        Err(_) => length.unwrap_or(u64::MAX),
    };
    Some(start..end)
}

/// Record the request, take the next act of its path and build the reply.
fn decide(shared: &Shared, mut request: SeenRequest) -> Reply {
    let mut paths = lock(&shared.paths);
    let entry = paths.get_mut(&request.path);
    let length = entry.as_ref().and_then(|e| e.length);
    request.range = request
        .headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("range"))
        .and_then(|(_, value)| parse_range(value, length));
    let range = request.range.clone();
    lock(&shared.requests).push(request);
    let Some(entry) = entry else {
        return plain(404);
    };
    let act = entry.take_act();
    match act {
        Act::Status(status) => plain(status),
        Act::RetryAfter { status, seconds } => with_header(plain(status), "Retry-After", seconds),
        Act::Redirect(location) => with_header(plain(302), "Location", location),
        Act::HtmlPage => html_page(),
        Act::ExpireAfter(limit) if entry.scripted_at.elapsed() >= limit => plain(403),
        Act::IgnoreRange => serve(shared.seed, entry, None, None),
        Act::CutAfter(sent) => serve(shared.seed, entry, range, Some(sent)),
        Act::ChangeFile => {
            entry.version += 1;
            serve(shared.seed, entry, range, None)
        }
        Act::Serve | Act::ExpireAfter(_) => serve(shared.seed, entry, range, None),
    }
}

fn plain(status: u16) -> Reply {
    Reply {
        status,
        headers: Vec::new(),
        body: Vec::new(),
        cut: None,
    }
}

fn with_header(mut reply: Reply, name: &str, value: impl ToString) -> Reply {
    reply.headers.push((name.to_owned(), value.to_string()));
    reply
}

fn html_page() -> Reply {
    let mut reply = with_header(plain(200), "Content-Type", "text/html");
    reply.body = b"<html><body>Please sign in</body></html>".to_vec();
    reply
}

fn serve(seed: u64, entry: &Entry, range: Option<Range<u64>>, cut: Option<u64>) -> Reply {
    let Some(length) = entry.length else {
        return plain(404);
    };
    let whole = content(seed, entry.version, length);
    let mut reply = with_header(plain(200), "Accept-Ranges", "bytes");
    reply.cut = cut;
    reply.body = whole;
    match range {
        Some(range) if range.start >= length => {
            reply.body.clear();
            reply.status = 416;
            with_header(reply, "Content-Range", format!("bytes */{length}"))
        }
        Some(range) => {
            let end = range.end.min(length);
            reply.body = reply.body[range.start as usize..end as usize].to_vec();
            reply.status = 206;
            let header = format!("bytes {}-{}/{length}", range.start, end - 1);
            with_header(reply, "Content-Range", header)
        }
        None => reply,
    }
}

async fn write_reply(stream: &mut TcpStream, reply: &Reply) -> io::Result<()> {
    let mut head = format!("HTTP/1.1 {} Fake\r\n", reply.status);
    for (name, value) in &reply.headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        reply.body.len()
    ));
    stream.write_all(head.as_bytes()).await?;
    let sent = reply
        .cut
        .map_or(reply.body.len(), |n| (n as usize).min(reply.body.len()));
    stream.write_all(&reply.body[..sent]).await?;
    stream.shutdown().await
}
