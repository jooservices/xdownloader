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

use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;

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
    /// Answer 207 with this XML as the body, the answer of a WebDAV server to `PROPFIND`.
    Multistatus(String),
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
    certificate: Option<Vec<u8>>,
    task: JoinHandle<Infallible>,
}

struct Shared {
    seed: u64,
    requests: Arc<Mutex<Vec<SeenRequest>>>,
    paths: Mutex<HashMap<String, Entry>>,
}

struct Entry {
    length: Option<u64>,
    headers: Vec<(String, String)>,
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
            headers: Vec::new(),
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
        Self::listen(seed, None).await
    }

    /// Like [`FakeServer::start`], but the address is `https` and the certificate is made by
    /// the server itself for `127.0.0.1` and `localhost`. No client trusts it unless the test
    /// gives it [`FakeServer::certificate`].
    ///
    /// # Panics
    /// When the machine cannot open a local socket or the certificate cannot be made.
    pub async fn start_tls(seed: u64) -> Self {
        Self::listen(seed, Some(self_signed())).await
    }

    async fn listen(seed: u64, tls: Option<(Vec<u8>, TlsAcceptor)>) -> Self {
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
        let scheme = if tls.is_some() { "https" } else { "http" };
        let (certificate, acceptor) = match tls {
            Some((der, acceptor)) => (Some(der), Some(acceptor)),
            None => (None, None),
        };
        let task = tokio::spawn(accept_loop(listener, Arc::clone(&shared), acceptor));
        Self {
            url: format!("{scheme}://127.0.0.1:{port}"),
            requests,
            shared,
            certificate,
            task,
        }
    }

    /// The certificate of a TLS server in DER form; `None` for a plain server.
    pub fn certificate(&self) -> Option<Vec<u8>> {
        self.certificate.clone()
    }

    /// Set the headers added to every answer of `path`, for example `Content-Disposition`,
    /// `ETag` or `Last-Modified`. An earlier call for the same path is replaced.
    pub fn headers(&self, path: &str, headers: &[(&str, &str)]) {
        lock(&self.shared.paths)
            .entry(path.to_owned())
            .or_insert_with(|| Entry::new(None))
            .headers = headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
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

fn self_signed() -> (Vec<u8>, TlsAcceptor) {
    let names = vec!["127.0.0.1".to_owned(), "localhost".to_owned()];
    let made = rcgen::generate_simple_self_signed(names).expect("make a certificate");
    let der = made.cert.der().to_vec();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.signing_key.serialize_der()));
    let config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)
        .expect("use the certificate");
    (der, TlsAcceptor::from(Arc::new(config)))
}

async fn accept_loop(
    listener: TcpListener,
    shared: Arc<Shared>,
    acceptor: Option<TlsAcceptor>,
) -> Infallible {
    loop {
        let (stream, _) = listener.accept().await.expect("accept a connection");
        tokio::spawn(connection(stream, Arc::clone(&shared), acceptor.clone()));
    }
}

async fn connection<S>(stream: S, shared: Arc<Shared>, acceptor: Option<TlsAcceptor>)
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // A client that leaves early, or that does not trust the certificate, is not an error of the test.
    let _ = match acceptor {
        Some(acceptor) => match acceptor.accept(stream).await {
            Ok(mut secured) => answer_one(&mut secured, &shared).await,
            Err(error) => Err(error),
        },
        None => {
            let mut stream = stream;
            answer_one(&mut stream, &shared).await
        }
    };
}

async fn answer_one<S>(stream: &mut S, shared: &Shared) -> io::Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let head = read_head(stream).await?;
    let request = parse_head(&head);
    let reply = decide(shared, request);
    write_reply(stream, &reply).await
}

async fn read_head<S: AsyncRead + Unpin>(stream: &mut S) -> io::Result<String> {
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
    let mut reply = act_reply(shared.seed, entry, act, range);
    reply.headers.extend(entry.headers.iter().cloned());
    reply
}

fn act_reply(seed: u64, entry: &mut Entry, act: Act, range: Option<Range<u64>>) -> Reply {
    match act {
        Act::Status(status) => plain(status),
        Act::RetryAfter { status, seconds } => with_header(plain(status), "Retry-After", seconds),
        Act::Redirect(location) => with_header(plain(302), "Location", location),
        Act::HtmlPage => html_page(),
        Act::Multistatus(xml) => multistatus(xml),
        Act::ExpireAfter(limit) if entry.scripted_at.elapsed() >= limit => plain(403),
        Act::IgnoreRange => serve(seed, entry, None, None),
        Act::CutAfter(sent) => serve(seed, entry, range, Some(sent)),
        Act::ChangeFile => {
            entry.version += 1;
            serve(seed, entry, range, None)
        }
        Act::Serve | Act::ExpireAfter(_) => serve(seed, entry, range, None),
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

fn multistatus(xml: String) -> Reply {
    let mut reply = with_header(plain(207), "Content-Type", "application/xml; charset=utf-8");
    reply.body = xml.into_bytes();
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

async fn write_reply<S: AsyncWrite + Unpin>(stream: &mut S, reply: &Reply) -> io::Result<()> {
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
