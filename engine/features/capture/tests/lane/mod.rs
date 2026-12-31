//! A lane over the local network that counts the connections it opens.

use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use tokio::net::TcpStream;
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};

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
