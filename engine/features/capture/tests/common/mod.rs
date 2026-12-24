//! What the tests share: a plain TCP lane and a small source that asks a server with HEAD and,
//! when HEAD is refused, for one byte. The real source and lane are other modules, so the tests
//! of this module bring their own.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use std::ops::Range;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use xd_core::control::Failure;
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};
use xd_core::source::{
    Fit, Item, Opened, Probe, RangedSource, Request, Source, SourceError, Transfer,
};

/// A check never loads, so this refuses to open anything.
pub struct NoLoad;

#[async_trait]
impl RangedSource for NoLoad {
    async fn open(
        &self,
        _req: &Request,
        _item: &Item,
        _range: Range<u64>,
        _lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        Err(SourceError::Permanent(Failure::new("test.no_load")))
    }
}

pub fn item(size: Option<u64>) -> Item {
    Item {
        name: String::new(),
        size,
        validator: None,
        modified: None,
        content_type: None,
        digests: vec![],
        mirrors: vec![],
    }
}

/// A lane over the local network that counts the connections it opens.
#[derive(Default)]
pub struct TcpLane {
    pub opened: AtomicU64,
}

impl TcpLane {
    async fn dial(host: &str, port: u16) -> Option<TcpStream> {
        TcpStream::connect((host, port)).await.ok()
    }
}

#[async_trait]
impl Lane for TcpLane {
    fn id(&self) -> &str {
        "local"
    }
    async fn lookup(&self, host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(host.parse().ok().map(|address| vec![address]))
    }
    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        match Self::dial(&to.host, to.port).await {
            Some(stream) => Ok(Box::new(stream)),
            None => Err(LaneError::Unreachable),
        }
    }
}

/// Asks with HEAD; on 405 asks for the first byte only. Counts every byte it receives.
pub struct WireSource {
    pub received: Arc<AtomicU64>,
}

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
}

impl WireSource {
    pub fn new() -> Self {
        Self {
            received: Arc::new(AtomicU64::new(0)),
        }
    }

    async fn ask(&self, req: &Request, lane: &dyn Lane, method: &str, range: bool) -> Answer {
        let rest = req.link.split_once("://").map_or("", |(_, rest)| rest);
        let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
        let (name, port) = host.split_once(':').unwrap_or((host, "80"));
        let target = Endpoint {
            host: name.into(),
            port: port.parse().unwrap_or(80),
        };
        let mut stream = lane.connect(&target).await.expect("connect");
        let extra = if range { "Range: bytes=0-0\r\n" } else { "" };
        let head = format!("{method} /{path} HTTP/1.1\r\nHost: {host}\r\n{extra}\r\n");
        stream.write_all(head.as_bytes()).await.expect("send");
        // Only the head of the answer is read, byte by byte: a check never wants the body.
        let mut raw = Vec::new();
        while !raw.ends_with(b"\r\n\r\n") {
            raw.push(stream.read_u8().await.expect("read"));
        }
        self.received.fetch_add(raw.len() as u64, Ordering::SeqCst);
        let text = String::from_utf8_lossy(&raw).into_owned();
        let mut lines = text.split("\r\n");
        let status = lines
            .next()
            .and_then(|l| l.split(' ').nth(1))
            .and_then(|s| s.parse().ok())
            .expect("status");
        let headers = lines
            .take_while(|l| !l.is_empty())
            .filter_map(|l| l.split_once(':'))
            .map(|(n, v)| (n.trim().to_lowercase(), v.trim().to_string()))
            .collect();
        Answer { status, headers }
    }
}

fn header<'a>(answer: &'a Answer, name: &str) -> Option<&'a str> {
    answer
        .headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

fn total(answer: &Answer) -> Option<u64> {
    match header(answer, "content-range") {
        Some(range) => range.rsplit('/').next().and_then(|n| n.parse().ok()),
        None => header(answer, "content-length").and_then(|n| n.parse().ok()),
    }
}

#[async_trait]
impl Source for WireSource {
    fn id(&self) -> &str {
        "wire"
    }
    fn fit(&self, _req: &Request) -> Fit {
        Fit::Generic
    }
    async fn probe(&self, req: &Request, lane: &dyn Lane) -> Result<Probe, SourceError> {
        let mut answer = self.ask(req, lane, "HEAD", false).await;
        if answer.status == 405 {
            answer = self.ask(req, lane, "GET", true).await;
        }
        match answer.status {
            200 | 206 => Ok(Probe {
                items: vec![item(total(&answer))],
                resumable: true,
            }),
            404 | 410 => Err(SourceError::Permanent(Failure::new("source.missing"))),
            _ => Err(SourceError::Transient {
                retry_after_secs: None,
            }),
        }
    }
    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(&NoLoad)
    }
}
