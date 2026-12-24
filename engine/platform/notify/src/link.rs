//! Where a message goes and how the connection to it is kept private.
//!
//! Every connection is opened over the [`Lane`] it is given. A lane looks the name up itself and
//! checks the address, so a private address is refused there.
use crate::NotifyError;
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName},
};
use std::net::IpAddr;
use std::sync::Arc;
use tokio_rustls::TlsConnector;
use xd_core::lane::{Endpoint, Lane, LaneError, Stream};

/// How the connection is protected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Secure {
    /// Not at all: only for a relay on the same computer or for a test.
    Plain,
    /// TLS from the first byte (HTTPS, SMTPS).
    Tls,
    /// Plain first, then the server is asked to switch to TLS (SMTP port 587).
    Starttls,
}

/// A server and the way to reach it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// Name or address, and port.
    pub server: Endpoint,
    /// How the connection is protected.
    pub secure: Secure,
    root: Option<Vec<u8>>,
}

impl Link {
    /// A server with the protection to use.
    pub fn new(host: &str, port: u16, secure: Secure) -> Self {
        Self {
            server: Endpoint {
                host: host.to_owned(),
                port,
            },
            secure,
            root: None,
        }
    }

    /// Trust only this certificate (DER), for example the one of a test server, instead of the certificates of the system.
    #[must_use]
    pub fn trusting(mut self, certificate: &[u8]) -> Self {
        self.root = Some(certificate.to_vec());
        self
    }

    fn config(&self) -> Result<Arc<ClientConfig>, NotifyError> {
        let mut roots = RootCertStore::empty();
        match &self.root {
            Some(der) => roots
                .add(CertificateDer::from(der.clone()))
                .map_err(|_| unavailable("tls.root"))?,
            None => {
                roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            }
        }
        let config = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        Ok(Arc::new(config))
    }
}

/// The service cannot be reached; `detail` is the code of the reason.
pub(crate) fn unavailable(code: &str) -> NotifyError {
    NotifyError::Unavailable {
        detail: Some(code.to_owned()),
    }
}

/// A connection that breaks while it is used.
impl From<std::io::Error> for NotifyError {
    fn from(_: std::io::Error) -> Self {
        unavailable("network.broken")
    }
}

fn lane_error(error: LaneError) -> NotifyError {
    unavailable(match error {
        LaneError::Unreachable => "network.unreachable",
        LaneError::Refused => "network.refused",
        LaneError::QuotaUsed => "lane.quota_used",
    })
}

/// One TCP connection over the lane: the lane resolves the name; the first address that answers wins.
async fn reach(lane: &dyn Lane, to: &Endpoint) -> Result<Box<dyn Stream>, NotifyError> {
    let addresses = match to.host.parse::<IpAddr>() {
        Ok(address) => Some(vec![address]),
        Err(_) => lane.lookup(&to.host).await.map_err(lane_error)?,
    };
    let targets = addresses.map_or_else(
        || vec![to.clone()],
        |list| {
            let named = |a: &IpAddr| Endpoint {
                host: a.to_string(),
                port: to.port,
            };
            list.iter().map(named).collect()
        },
    );
    let mut last = unavailable("network.unreachable");
    for target in targets {
        match lane.connect(&target).await {
            Ok(stream) => return Ok(stream),
            Err(error) => last = lane_error(error),
        }
    }
    Err(last)
}

/// Opens the connection; with [`Secure::Tls`] it is protected already.
pub(crate) async fn open(lane: &dyn Lane, link: &Link) -> Result<Box<dyn Stream>, NotifyError> {
    let stream = reach(lane, &link.server).await?;
    match link.secure {
        Secure::Tls => upgrade(stream, link).await,
        Secure::Plain | Secure::Starttls => Ok(stream),
    }
}

/// Starts TLS on an open connection and checks the certificate against the name of the server.
pub(crate) async fn upgrade(
    stream: Box<dyn Stream>,
    link: &Link,
) -> Result<Box<dyn Stream>, NotifyError> {
    let name =
        ServerName::try_from(link.server.host.clone()).map_err(|_| unavailable("tls.name"))?;
    let tls = TlsConnector::from(link.config()?)
        .connect(name, stream)
        .await
        .map_err(|_| unavailable("tls.failed"))?;
    Ok(Box::new(tls))
}
