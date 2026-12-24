use async_trait::async_trait;
use std::net::IpAddr;
use tokio::net::TcpStream;
use xd_core::{
    control::Failure,
    lane::{Endpoint, Lane, LaneError, Stream},
    source::{Probe, Request, SourceError},
};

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
