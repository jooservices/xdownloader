//! HTTP/3 over a lane's bound address, with a short connection deadline.
use bytes::{Buf, Bytes};
use futures_util::{StreamExt, stream};
use hyper::{Request, Response, header::HOST};
use rustls::{ClientConfig, RootCertStore, pki_types::CertificateDer};
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use xd_core::{
    lane::{Binding, Endpoint, Lane},
    source::{ByteStream, Purpose, SourceError, TransientReason},
};

const MEMORY_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// One QUIC connection carrying HTTP/3 requests.
pub struct H3Client(Arc<ClientInner>);

struct ClientInner {
    sender: tokio::sync::Mutex<h3::client::SendRequest<h3_quinn::OpenStreams, Bytes>>,
    _endpoint: quinn::Endpoint,
}

/// Whether HTTP/3 worked for each host, remembered for 24 hours.
pub struct H3Memory(Mutex<HashMap<String, (bool, Instant)>>);

impl Default for H3Memory {
    fn default() -> Self {
        Self(Mutex::new(HashMap::new()))
    }
}

impl H3Memory {
    /// The remembered result, if it has not expired.
    #[must_use]
    pub fn result(&self, host: &str) -> Option<bool> {
        let mut entries = lock(&self.0);
        let (works, since) = entries.get(host).copied()?;
        if since.elapsed() < MEMORY_FOR {
            return Some(works);
        }
        entries.remove(host);
        None
    }

    /// Remembers whether HTTP/3 connected to `host`.
    pub fn remember(&self, host: &str, works: bool) {
        lock(&self.0).insert(host.to_owned(), (works, Instant::now()));
    }
}

/// The advertised HTTP/3 port for each origin, remembered for 24 hours.
#[derive(Default)]
pub(crate) struct H3Offers(Mutex<HashMap<String, (u16, Instant)>>);

impl H3Offers {
    pub(crate) fn remember(&self, origin: &str, port: u16) {
        lock(&self.0).insert(origin.to_owned(), (port, Instant::now()));
    }

    pub(crate) fn port(&self, origin: &str) -> Option<u16> {
        let mut entries = lock(&self.0);
        let (port, since) = entries.get(origin).copied()?;
        if since.elapsed() < MEMORY_FOR {
            return Some(port);
        }
        entries.remove(origin);
        None
    }
}

/// The HTTP/3 port in an `Alt-Svc` value such as `h3=":443"`.
///
/// Other authorities are ignored so the alternative service stays on the origin host.
#[must_use]
pub fn offers_h3(alt_svc: &str) -> Option<u16> {
    alt_svc
        .split(',')
        .filter_map(service_port)
        .find(|port| *port != 0)
}

fn service_port(service: &str) -> Option<u16> {
    let (protocol, value) = service.trim().split_once('=')?;
    if protocol.trim() != "h3" {
        return None;
    }
    let quoted = value.trim().split(';').next()?.trim();
    let authority = quoted.strip_prefix('"')?.strip_suffix('"')?;
    authority.strip_prefix(':')?.parse().ok()
}

/// Opens one QUIC connection to an IP endpoint, or returns `None` within `within`.
///
/// A hostname must be resolved through a lane with [`connect_on_lane`].
pub async fn connect(
    host: &Endpoint,
    binding: Option<Binding>,
    within: Duration,
) -> Option<H3Client> {
    let binding = binding?;
    let address = host.host.parse::<IpAddr>().ok()?;
    connect_address(
        host,
        SocketAddr::new(address, host.port),
        &binding,
        within,
        None,
    )
    .await
}

pub(crate) async fn connect_on_lane(
    host: &Endpoint,
    binding: Option<Binding>,
    lane: &dyn Lane,
    purpose: Purpose,
    within: Duration,
    certificates: Option<&[u8]>,
) -> Option<H3Client> {
    let binding = binding?;
    let addresses = xd_net_kit::resolve(lane, host, purpose).await.ok()?;
    if addresses.is_empty() {
        return None;
    }
    let deadline = tokio::time::Instant::now() + within;
    for address in addresses {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return None;
        }
        if let Some(client) = connect_address(
            host,
            SocketAddr::new(address, host.port),
            &binding,
            left,
            certificates,
        )
        .await
        {
            return Some(client);
        }
    }
    None
}

async fn connect_address(
    host: &Endpoint,
    remote: SocketAddr,
    binding: &Binding,
    within: Duration,
    certificates: Option<&[u8]>,
) -> Option<H3Client> {
    let socket = xd_net_kit::bind_udp(binding, remote.ip()).ok()?;
    let mut endpoint = quinn::Endpoint::new(
        quinn::EndpointConfig::default(),
        None,
        socket,
        Arc::new(quinn::TokioRuntime),
    )
    .ok()?;
    endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(client_config(certificates)).ok()?,
    )));
    let connected = tokio::time::timeout(within, async {
        let connecting = endpoint.connect(remote, &host.host).ok()?;
        let quic = connecting.await.ok()?;
        h3::client::new(h3_quinn::Connection::new(quic)).await.ok()
    })
    .await
    .ok()??;
    let (mut connection, sender) = connected;
    tokio::spawn(async move {
        let _ = connection.wait_idle().await;
    });
    Some(H3Client(Arc::new(ClientInner {
        sender: tokio::sync::Mutex::new(sender),
        _endpoint: endpoint,
    })))
}

fn client_config(certificate: Option<&[u8]>) -> ClientConfig {
    let mut roots = RootCertStore::empty();
    let certificates: Vec<Vec<u8>> = certificate
        .map_or_else(xd_net_kit::system_certificates, |certificate| {
            vec![certificate.to_vec()]
        });
    roots.add_parsable_certificates(
        certificates
            .into_iter()
            .map(CertificateDer::from)
            .collect::<Vec<_>>(),
    );
    let mut config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h3".to_vec()];
    config
}

impl H3Client {
    /// Sends one request and returns its response head and streaming body.
    pub async fn send(&self, request: Request<Bytes>) -> Result<Response<ByteStream>, SourceError> {
        let (parts, body) = request.into_parts();
        let mut outbound = Request::from_parts(parts, ());
        outbound.headers_mut().remove(HOST);
        let mut sender = self.0.sender.lock().await;
        let mut stream = sender
            .send_request(outbound)
            .await
            .map_err(|_| interrupted())?;
        drop(sender);
        if !body.is_empty() {
            stream.send_data(body).await.map_err(|_| interrupted())?;
        }
        stream.finish().await.map_err(|_| interrupted())?;
        let response = stream.recv_response().await.map_err(|_| interrupted())?;
        let (parts, ()) = response.into_parts();
        let owner = Arc::clone(&self.0);
        let body = stream::try_unfold((stream, owner), |(mut stream, owner)| async move {
            let Some(mut chunk) = stream.recv_data().await.map_err(|_| interrupted())? else {
                return Ok(None);
            };
            let bytes = chunk.copy_to_bytes(chunk.remaining());
            Ok(Some((bytes, (stream, owner))))
        })
        .boxed();
        Ok(Response::from_parts(parts, body))
    }
}

fn interrupted() -> SourceError {
    SourceError::Transient {
        reason: TransientReason::Interrupted,
        retry_after_secs: None,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_h3_transport_failure_is_interrupted() {
        assert!(matches!(
            interrupted(),
            SourceError::Transient {
                reason: TransientReason::Interrupted,
                retry_after_secs: None,
            }
        ));
    }

    #[test]
    fn alt_svc_h3_port_is_read_without_accepting_another_host_ac1() {
        assert_eq!(offers_h3("h2=\":443\", h3=\":8443\"; ma=86400"), Some(8443));
        for value in [
            "h2=\":443\"",
            "h3=\"other.test:443\"",
            "h3=\":0\"",
            "h3=:443",
        ] {
            assert_eq!(offers_h3(value), None, "{value}");
        }
    }

    #[test]
    fn h3_memory_remembers_a_result_for_24_hours_ac1() {
        let memory = H3Memory::default();
        memory.remember("files.test", false);
        assert_eq!(memory.result("files.test"), Some(false));
        assert_eq!(memory.result("other.test"), None);
        lock(&memory.0).insert(
            "old.test".to_owned(),
            (true, Instant::now() - MEMORY_FOR - Duration::from_secs(1)),
        );
        assert_eq!(memory.result("old.test"), None);
        assert!(!lock(&memory.0).contains_key("old.test"));
    }

    #[test]
    fn advertised_ports_expire_after_24_hours_ac1() {
        let offers = H3Offers::default();
        offers.remember("files.test:443", 8443);
        assert_eq!(offers.port("files.test:443"), Some(8443));
        lock(&offers.0).insert(
            "old.test:443".to_owned(),
            (9443, Instant::now() - MEMORY_FOR - Duration::from_secs(1)),
        );
        assert_eq!(offers.port("old.test:443"), None);
        assert!(!lock(&offers.0).contains_key("old.test:443"));
    }

    #[tokio::test]
    async fn public_connect_requires_a_binding_and_lane_resolved_ip_ac1() {
        let named = Endpoint {
            host: "files.test".to_owned(),
            port: 443,
        };
        let bound = Binding {
            device: None,
            address: Some(IpAddr::from([127, 0, 0, 1])),
        };
        assert!(
            connect(&named, Some(bound), Duration::from_millis(1))
                .await
                .is_none()
        );
        let ip = Endpoint {
            host: "127.0.0.1".to_owned(),
            port: 443,
        };
        assert!(connect(&ip, None, Duration::from_millis(1)).await.is_none());
    }
}
