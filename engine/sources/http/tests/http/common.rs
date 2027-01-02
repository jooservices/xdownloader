use async_trait::async_trait;
use futures_util::StreamExt;
use std::{
    net::IpAddr,
    ops::Range,
    sync::{Arc, Mutex},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
};
use xd_core::{
    control::Failure,
    lane::{Binding, Endpoint, Lane, LaneError, Stream},
    source::{Item, Opened, Probe, Request, Source, SourceError, Transfer},
};
use xd_source_http::HttpSource;
use xd_test_kit::SeenRequest;

pub use xd_test_kit::TcpLane;

/// A lane that ignores the name and port of the endpoint and connects to a fixed local port.
pub struct MapLane {
    pub port: u16,
    pub seen: std::sync::Mutex<Vec<Endpoint>>,
}

impl MapLane {
    pub fn new(port: u16) -> Self {
        Self {
            port,
            seen: std::sync::Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl Lane for MapLane {
    fn id(&self) -> &str {
        "map"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        self.seen.lock().unwrap().push(to.clone());
        let stream = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}

/// A lane that cannot connect.
pub struct FailLane(pub LaneError);

#[async_trait]
impl Lane for FailLane {
    fn id(&self) -> &str {
        "fail"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        Err(match self.0 {
            LaneError::Unreachable => LaneError::Unreachable,
            LaneError::Refused => LaneError::Refused,
            LaneError::QuotaUsed => LaneError::QuotaUsed,
        })
    }
}

pub fn request(link: &str) -> Request {
    Request {
        link: link.to_owned(),
        ..Request::default()
    }
}

/// The failure inside `Permanent`; any other error is a failure of the test.
pub fn permanent(error: SourceError) -> Failure {
    match error {
        SourceError::Permanent(failure) => failure,
        other => panic!("expected Permanent, got {other:?}"),
    }
}

pub fn only_item(probe: Probe) -> xd_core::source::Item {
    let mut items = probe.items;
    assert_eq!(items.len(), 1);
    items.remove(0)
}

/// Asks `source` for one range of the item, as the core does.
pub async fn open_with(
    source: &HttpSource,
    req: &Request,
    item: &Item,
    range: Range<u64>,
) -> Result<Opened, SourceError> {
    open_with_lane(source, req, item, range, &TcpLane).await
}

/// Like [`open_with`], over the lane given.
pub async fn open_with_lane(
    source: &HttpSource,
    req: &Request,
    item: &Item,
    range: Range<u64>,
    lane: &dyn Lane,
) -> Result<Opened, SourceError> {
    let Transfer::Ranged(ranged) = source.transfer() else {
        panic!("the http source is ranged");
    };
    ranged.open(req, item, range, lane).await
}

/// Every byte of an answer.
pub async fn collect(opened: Opened) -> Vec<u8> {
    let mut stream = opened.stream;
    let mut bytes = Vec::new();
    while let Some(part) = stream.next().await {
        bytes.extend_from_slice(&part.unwrap());
    }
    bytes
}

/// The value of a header the server received, whatever the case of its name.
pub fn sent(seen: &SeenRequest, name: &str) -> Option<String> {
    seen.headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.clone())
}

/// A plain HTTP proxy that forwards `http://` requests; it logs the first line of each.
async fn forward_one(stream: TcpStream, log: Arc<Mutex<Vec<String>>>) {
    let mut reader = BufReader::new(stream);
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).await.unwrap_or(0) == 0 {
        return;
    }
    let first = req_line.trim().to_owned();
    log.lock().unwrap().push(first.clone());
    let mut header_block = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        header_block.push_str(&line);
    }
    let parts: Vec<&str> = first.split_whitespace().collect();
    if parts.len() != 3 {
        return;
    }
    let Some(rest) = parts[1].strip_prefix("http://") else {
        return;
    };
    let (auth, path) = rest.find('/').map_or((rest, "/"), |idx| rest.split_at(idx));
    let Ok(mut upstream) = TcpStream::connect(auth).await else {
        return;
    };
    let head = format!("{} {path} {}\r\n{header_block}\r\n", parts[0], parts[2]);
    if upstream.write_all(head.as_bytes()).await.is_err() {
        return;
    }
    let mut client = reader.into_inner();
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
}

pub async fn start_proxy() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let log: Arc<Mutex<Vec<String>>> = Arc::default();
    let log_loop = Arc::clone(&log);
    tokio::spawn(async move {
        while let Ok((conn, _)) = listener.accept().await {
            tokio::spawn(forward_one(conn, Arc::clone(&log_loop)));
        }
    });
    (port, log)
}

/// A lane for a source with its own sockets (`wreq`): it looks names up and has a binding, and it
/// fails the test when anything calls `connect`.
pub struct BoundLane {
    pub binding: Option<(Option<String>, Option<IpAddr>)>,
    pub names: Option<Vec<IpAddr>>,
}

impl BoundLane {
    /// No card chosen, and every name is `127.0.0.1`.
    pub fn loopback() -> Self {
        Self {
            binding: Some((None, None)),
            names: Some(vec![IpAddr::from([127, 0, 0, 1])]),
        }
    }

    pub fn bound_to(address: IpAddr) -> Self {
        Self {
            binding: Some((None, Some(address))),
            ..Self::loopback()
        }
    }
}

#[async_trait]
impl Lane for BoundLane {
    fn id(&self) -> &str {
        "bound"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(self.names.clone())
    }

    async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        panic!("a browser-like connection never calls Lane::connect");
    }

    fn binding(&self) -> Option<Binding> {
        self.binding
            .clone()
            .map(|(device, address)| Binding { device, address })
    }
}

/// The same request with the switch of the browser-like connection turned on.
pub fn like_a_browser(link: &str) -> Request {
    let mut req = request(link);
    req.options.insert(
        xd_net_kit::BROWSER_LIKE_OPTION.to_owned(),
        serde_json::json!(true),
    );
    req
}
