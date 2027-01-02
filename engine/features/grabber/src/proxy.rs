//! The proxy of one scan: every request of the browser goes through the Lane and net-kit.
//!
//! It listens on `127.0.0.1`, port 0, for one scan only. `CONNECT host:port` (https) opens a tunnel
//! with [`xd_net_kit::connect`]; any other method with an absolute `http://` address is sent with
//! [`xd_net_kit::Client::send`]. The purpose of a request is [`Purpose::User`] for the host and
//! port of the link that was asked and [`Purpose::Page`] for every other, so the rule of net-kit
//! that keeps a page away from private addresses also holds here. A refused request is answered
//! `403` with no body and recorded with its failure code. Nothing is logged.
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::{HeaderMap, Method, Request, Response, body::Incoming, header::HeaderName};
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use url::{Host, Url};
use xd_core::control::Failure;
use xd_core::lane::{Endpoint, Lane};
use xd_core::source::{Purpose, SourceError};
use xd_net_kit::{Client, Proxy as UserProxy};

/// The longest head of a request taken from the browser.
const MAX_HEAD: usize = 64 * 1024;
/// The longest body of a request taken from the browser (a form, a beacon).
const MAX_BODY: usize = 8 * 1024 * 1024;

const FORBIDDEN: &[u8] =
    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const BAD_REQUEST: &[u8] =
    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Headers that belong to one connection and are not passed on.
const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// A request that the proxy refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// The host that was asked, without port and path.
    pub(crate) host: String,
    pub(crate) port: u16,
    pub(crate) failure: Failure,
}

/// A host and port as the browser writes them in a `CONNECT` or an absolute address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Origin {
    pub(crate) host: String,
    pub(crate) port: u16,
}

impl Origin {
    /// The origin of a link.
    pub(crate) fn of(url: &Url) -> Option<Self> {
        let host = match url.host()? {
            Host::Domain(name) => name.to_ascii_lowercase(),
            Host::Ipv4(address) => address.to_string(),
            Host::Ipv6(address) => address.to_string(),
        };
        Some(Self {
            host,
            port: url.port_or_known_default()?,
        })
    }

    /// `host:port` or `[v6]:port` as it is in a `CONNECT`.
    fn of_authority(text: &str) -> Option<Self> {
        let (host, port) = text.rsplit_once(':')?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        Some(Self {
            host: host.to_ascii_lowercase(),
            port: port.parse().ok()?,
        })
    }
}

struct Shared {
    lane: Arc<dyn Lane>,
    asked: Origin,
    user_proxy: Option<UserProxy>,
    refused: Mutex<Vec<Refusal>>,
}

impl Shared {
    fn purpose(&self, to: &Origin) -> Purpose {
        if *to == self.asked {
            Purpose::User
        } else {
            Purpose::Page
        }
    }

    fn refuse(&self, to: &Origin, failure: Failure) {
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Refusal {
                host: to.host.clone(),
                port: to.port,
                failure,
            });
    }
}

/// The proxy of one scan. It stops when it is dropped.
pub(crate) struct Proxy {
    port: u16,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Drop for Proxy {
    fn drop(&mut self) {
        // The task owns every connection of the browser: they end with it.
        self.task.abort();
    }
}

impl Proxy {
    /// Starts listening. `asked` is the origin of the link of the scan.
    ///
    /// # Errors
    /// The listener could not be opened.
    pub(crate) async fn start(
        lane: Arc<dyn Lane>,
        asked: Origin,
        user_proxy: Option<UserProxy>,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((IpAddr::V4(Ipv4Addr::LOCALHOST), 0)).await?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared {
            lane,
            asked,
            user_proxy,
            refused: Mutex::new(Vec::new()),
        });
        let task = tokio::spawn(accept(listener, Arc::clone(&shared)));
        Ok(Self { port, shared, task })
    }

    /// The port the browser is told to use.
    pub(crate) fn port(&self) -> u16 {
        self.port
    }

    /// Every request that was refused so far, in order.
    pub(crate) fn refusals(&self) -> Vec<Refusal> {
        self.shared
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                connections.spawn(serve(stream, Arc::clone(&shared)));
            }
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
        }
    }
}

/// The first line and the headers of a request, and the bytes that came after them.
struct Head {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    rest: Vec<u8>,
}

impl Head {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn parse_head(bytes: &[u8], end: usize) -> Option<Head> {
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let (method, target) = (first.next()?, first.next()?);
    let headers = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();
    Some(Head {
        method: method.to_owned(),
        target: target.to_owned(),
        headers,
        rest: bytes[end + 4..].to_vec(),
    })
}

async fn read_head(stream: &mut TcpStream) -> Option<Head> {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            return parse_head(&bytes, end);
        }
        if bytes.len() > MAX_HEAD {
            return None;
        }
    }
}

async fn serve(mut stream: TcpStream, shared: Arc<Shared>) {
    let Some(head) = read_head(&mut stream).await else {
        return;
    };
    if head.method.eq_ignore_ascii_case("CONNECT") {
        tunnel(stream, head, &shared).await;
    } else {
        forward(stream, head, &shared).await;
    }
}

/// The failure of a request that net-kit could not send.
fn failure_of(error: SourceError) -> Failure {
    match error {
        SourceError::Permanent(failure) => failure,
        SourceError::Transient { .. } | SourceError::Changed | SourceError::AuthRequired => {
            Failure::new("network.unreachable")
        }
    }
}

async fn tunnel(mut stream: TcpStream, head: Head, shared: &Shared) {
    let Some(to) = Origin::of_authority(&head.target) else {
        let _ = stream.write_all(BAD_REQUEST).await;
        return;
    };
    let endpoint = Endpoint {
        host: to.host.clone(),
        port: to.port,
    };
    let opened = xd_net_kit::connect(shared.lane.as_ref(), &endpoint, shared.purpose(&to)).await;
    let mut upstream = match opened {
        Ok(upstream) => upstream,
        Err(failure) => {
            shared.refuse(&to, failure);
            let _ = stream.write_all(FORBIDDEN).await;
            return;
        }
    };
    let ready = stream
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await;
    if ready.is_ok() && upstream.write_all(&head.rest).await.is_ok() {
        let _ = copy_bidirectional(&mut stream, &mut upstream).await;
    }
}

async fn forward(mut stream: TcpStream, head: Head, shared: &Shared) {
    let Some((request, to)) = build_request(&mut stream, head, shared).await else {
        let _ = stream.write_all(BAD_REQUEST).await;
        return;
    };
    match client().send(shared.lane.as_ref(), request).await {
        Ok(response) => {
            let _ = relay(&mut stream, response).await;
        }
        Err(error) => {
            shared.refuse(&to, failure_of(error));
            let _ = stream.write_all(FORBIDDEN).await;
        }
    }
}

fn client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(Client::system)
}

fn hop_by_hop(name: &str) -> bool {
    HOP_BY_HOP.iter().any(|hop| name.eq_ignore_ascii_case(hop))
}

/// Reads the body that the head announces, after the bytes that came with it.
async fn read_body(stream: &mut TcpStream, head: &mut Head) -> Option<Bytes> {
    if head.header("transfer-encoding").is_some() {
        return None;
    }
    let length: usize = match head.header("content-length") {
        Some(text) => text.parse().ok()?,
        None => 0,
    };
    if length > MAX_BODY {
        return None;
    }
    let mut body = std::mem::take(&mut head.rest);
    while body.len() < length {
        let mut chunk = vec![0_u8; (length - body.len()).min(64 * 1024)];
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Some(Bytes::from(body))
}

async fn build_request(
    stream: &mut TcpStream,
    mut head: Head,
    shared: &Shared,
) -> Option<(Request<Bytes>, Origin)> {
    let url = Url::parse(&head.target)
        .ok()
        .filter(|url| url.scheme() == "http")?;
    let to = Origin::of(&url)?;
    let method = Method::from_bytes(head.method.as_bytes()).ok()?;
    let body = read_body(stream, &mut head).await?;
    let mut request = Request::builder().method(method).uri(url.as_str());
    for (name, value) in head.headers.iter().filter(|(name, _)| !hop_by_hop(name)) {
        request = request.header(name, value);
    }
    let mut request = request.body(body).ok()?;
    request.extensions_mut().insert(shared.purpose(&to));
    if let Some(proxy) = &shared.user_proxy {
        request.extensions_mut().insert(proxy.clone());
    }
    Some((request, to))
}

fn status_line_and_headers(status: hyper::StatusCode, headers: &HeaderMap) -> Vec<u8> {
    let mut out = format!(
        "HTTP/1.1 {} {}\r\n",
        status.as_u16(),
        status.canonical_reason().unwrap_or("Unknown")
    )
    .into_bytes();
    for (name, value) in headers
        .iter()
        .filter(|(name, _)| !hop_by_hop(name.as_str()))
    {
        out.extend_from_slice(name_bytes(name));
        out.extend_from_slice(b": ");
        out.extend_from_slice(value.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out
}

fn name_bytes(name: &HeaderName) -> &[u8] {
    name.as_str().as_bytes()
}

/// Writes the answer as it comes: the head, then each piece of the body. The body ends with the
/// connection, so the length of a body that arrived in pieces is not needed.
async fn relay(stream: &mut TcpStream, response: Response<Incoming>) -> io::Result<()> {
    let (parts, mut body) = response.into_parts();
    stream
        .write_all(&status_line_and_headers(parts.status, &parts.headers))
        .await?;
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else { break };
        if let Some(data) = frame.data_ref() {
            stream.write_all(data).await?;
        }
    }
    stream.shutdown().await
}

#[cfg(test)]
mod tests;
