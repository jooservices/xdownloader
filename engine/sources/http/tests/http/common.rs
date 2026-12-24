use async_trait::async_trait;
use futures_util::StreamExt;
use std::{net::IpAddr, ops::Range};
use tokio::net::TcpStream;
use xd_core::{
    control::Failure,
    lane::{Endpoint, Lane, LaneError, Stream},
    source::{Item, Opened, Probe, Request, Source, SourceError, Transfer},
};
use xd_source_http::HttpSource;
use xd_test_kit::SeenRequest;

/// A lane that opens a plain TCP connection to the endpoint it is given.
pub struct TcpLane;

#[async_trait]
impl Lane for TcpLane {
    fn id(&self) -> &str {
        "tcp"
    }

    async fn lookup(&self, _host: &str) -> Result<Option<Vec<IpAddr>>, LaneError> {
        Ok(None)
    }

    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError> {
        let stream = TcpStream::connect((to.host.as_str(), to.port))
            .await
            .map_err(|_| LaneError::Refused)?;
        Ok(Box::new(stream))
    }
}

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
    let Transfer::Ranged(ranged) = source.transfer() else {
        panic!("the http source is ranged");
    };
    ranged.open(req, item, range, &TcpLane).await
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
