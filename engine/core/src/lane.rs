//! A way through the network: a card, a proxy, a satellite.
use async_trait::async_trait;
use std::net::IpAddr;
use tokio::io::{AsyncRead, AsyncWrite};

/// Where to connect to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    /// Name or address.
    pub host: String,
    /// Port.
    pub port: u16,
}
/// An open connection.
pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}
/// Why a lane has no connection.
#[derive(Debug, PartialEq, Eq)]
pub enum LaneError {
    /// Nobody answered in time: `network.unreachable`.
    Unreachable,
    /// The other side or a rule said no: `network.refused`.
    Refused,
    /// The allowance of this line is used up: `lane.quota_used`.
    QuotaUsed,
}
/// For a source with its own sockets (UDP, torrent): what to bind to.
pub struct Binding {
    /// Name of the card.
    pub device: Option<String>,
    /// Address of the card.
    pub address: Option<IpAddr>,
}
/// The lanes a running transfer may use now. Ask again before every new connection.
#[async_trait]
pub trait Lanes: Send + Sync {
    /// Best first. Empty: use nothing and wait for `changed`.
    fn allowed(&self) -> Vec<std::sync::Arc<dyn Lane>>;
    /// Returns when the list changed. Connections over a lane that left the list are closed at once.
    async fn changed(&self);
}
/// One way through the network.
#[async_trait]
pub trait Lane: Send + Sync {
    /// Stable id such as `direct`, `wan:eth1`, `satellite:nas`.
    fn id(&self) -> &str;
    /// Looks a name up over this lane only. `None`: the other end does it, for example a proxy; then `connect` gets the name.
    async fn lookup(&self, host: &str) -> Result<Option<Vec<IpAddr>>, LaneError>;
    /// Opens one TCP connection to one address and uses no other way.
    async fn connect(&self, to: &Endpoint) -> Result<Box<dyn Stream>, LaneError>;
    /// `None`: this lane carries TCP only, so a source with own sockets must not use it.
    fn binding(&self) -> Option<Binding> {
        None
    }
}
