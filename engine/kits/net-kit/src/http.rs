//! One request over one connection: HTTP/2 when the server offers it, HTTP/1.1 otherwise.
//!
//! The address of the request is absolute, `http` or `https`, and carries no name and password.
//! TLS offers `h2` and `http/1.1`; a plain `http` link is always HTTP/1.1. When an HTTP/2
//! connection fails, a request that may be sent twice (`GET`, `HEAD`, `PUT`, `DELETE`, `OPTIONS`,
//! `TRACE`) goes again over a new HTTP/1.1 connection; any other request ends with a transient
//! error, because the server may have done what it asked. Who chose the address is read from the
//! extensions of the request ([`Purpose`]); without it the address counts as one of a page, so
//! the home network is refused.
use bytes::Bytes;
use http_body_util::Full;
use hyper::{
    HeaderMap, Request, Response, Uri,
    body::Incoming,
    client::conn::{http1, http2},
    header::{CONNECTION, HOST, HeaderValue},
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName},
};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::TlsConnector;
use xd_core::{
    control::Failure,
    lane::{Endpoint, Lane},
    source::{Purpose, SourceError},
};

use crate::connect;

/// Sends requests over the stream of a lane.
pub struct Client {
    h2: bool,
    /// Offers `h2` and `http/1.1`.
    offering: Arc<ClientConfig>,
    /// Offers `http/1.1` only.
    http1: Arc<ClientConfig>,
}

impl Client {
    /// Trusts the certificates of the system. HTTP/2 is on.
    pub fn system() -> Self {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Self::with_roots(&roots)
    }

    /// Trusts only this certificate (DER), for example the one of a test server. HTTP/2 is on.
    ///
    /// # Errors
    /// When the bytes are not a certificate.
    pub fn trusting(certificate: &[u8]) -> Result<Self, rustls::Error> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(certificate.to_vec()))?;
        Ok(Self::with_roots(&roots))
    }

    /// Turns HTTP/2 on or off, the setting `http2`. Off: only `http/1.1` is offered.
    #[must_use]
    pub fn with_h2(mut self, on: bool) -> Self {
        self.h2 = on;
        self
    }

    fn with_roots(roots: &RootCertStore) -> Self {
        Self {
            h2: true,
            offering: tls_config(roots, &[b"h2", b"http/1.1"]),
            http1: tls_config(roots, &[b"http/1.1"]),
        }
    }

    /// Sends the request and returns the answer as soon as its head has come; the body follows.
    ///
    /// Redirects are not followed. A `Purpose` in the extensions of the request tells who chose
    /// the address.
    ///
    /// # Errors
    /// `source.bad_link` for an address that is not `http` or `https`; a failed connection or
    /// handshake; a connection that broke before the answer came.
    pub async fn send(
        &self,
        lane: &dyn Lane,
        request: Request<Bytes>,
    ) -> Result<Response<Incoming>, SourceError> {
        let target = Target::of(&request)?;
        let first = self.attempt(lane, &target, &request, self.h2).await;
        let last = match first {
            Err(Failed::Http2) if request.method().is_idempotent() => {
                self.attempt(lane, &target, &request, false).await
            }
            other => other,
        };
        last.map_err(Failed::into_source)
    }

    async fn attempt(
        &self,
        lane: &dyn Lane,
        target: &Target,
        request: &Request<Bytes>,
        offer_h2: bool,
    ) -> Result<Response<Incoming>, Failed> {
        let stream = connect(lane, &target.endpoint, target.purpose)
            .await
            .map_err(|failure| Failed::Source(connect_error(failure)))?;
        if !target.secure {
            return exchange(stream, false, request).await;
        }
        let config = if offer_h2 {
            &self.offering
        } else {
            &self.http1
        };
        let tls = TlsConnector::from(Arc::clone(config))
            .connect(target.name.clone(), stream)
            .await
            .map_err(|error| Failed::Source(tls_error(error)))?;
        let h2 = matches!(tls.get_ref().1.alpn_protocol(), Some(b"h2"));
        exchange(tls, h2, request).await
    }
}

fn tls_config(roots: &RootCertStore, protocols: &[&[u8]]) -> Arc<ClientConfig> {
    let mut config = ClientConfig::builder()
        .with_root_certificates(roots.clone())
        .with_no_client_auth();
    config.alpn_protocols = protocols.iter().map(|name| name.to_vec()).collect();
    Arc::new(config)
}

/// Where a request goes, and who chose it.
struct Target {
    secure: bool,
    endpoint: Endpoint,
    name: ServerName<'static>,
    purpose: Purpose,
}

impl Target {
    fn of(request: &Request<Bytes>) -> Result<Self, SourceError> {
        let uri = request.uri();
        let secure = match uri.scheme_str() {
            Some("http") => false,
            Some("https") => true,
            _ => return Err(bad_link()),
        };
        let host = uri
            .host()
            .unwrap_or_default()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let name = ServerName::try_from(host.to_owned()).map_err(|_| bad_link())?;
        let port = uri.port_u16().unwrap_or(if secure { 443 } else { 80 });
        Ok(Self {
            secure,
            endpoint: Endpoint {
                host: host.to_owned(),
                port,
            },
            name,
            purpose: request
                .extensions()
                .get::<Purpose>()
                .copied()
                .unwrap_or(Purpose::Page),
        })
    }
}

/// Why one try failed. A failed HTTP/2 connection may be tried again over HTTP/1.1.
enum Failed {
    Http2,
    Source(SourceError),
}

impl Failed {
    fn into_source(self) -> SourceError {
        match self {
            Self::Http2 => interrupted(),
            Self::Source(error) => error,
        }
    }
}

async fn exchange<S>(
    io: S,
    h2: bool,
    request: &Request<Bytes>,
) -> Result<Response<Incoming>, Failed>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    if h2 {
        over_http2(io, http2_request(request))
            .await
            .map_err(|_| Failed::Http2)
    } else {
        over_http1(io, http1_request(request)).await.map_err(broken)
    }
}

async fn over_http1<S>(
    io: S,
    request: Request<Full<Bytes>>,
) -> Result<Response<Incoming>, hyper::Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = http1::handshake(TokioIo::new(io)).await?;
    tokio::spawn(connection);
    sender.send_request(request).await
}

/// The window of a stream grows with the speed of the line; the usual 64 KiB would hold a
/// download on a line with a long way.
async fn over_http2<S>(
    io: S,
    request: Request<Full<Bytes>>,
) -> Result<Response<Incoming>, hyper::Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = http2::Builder::new(TokioExecutor::new())
        .adaptive_window(true)
        .handshake(TokioIo::new(io))
        .await?;
    tokio::spawn(connection);
    sender.send_request(request).await
}

/// HTTP/1.1 wants the path only, the site in `Host`, and one request for the connection.
fn http1_request(request: &Request<Bytes>) -> Request<Full<Bytes>> {
    let uri = request.uri();
    let mut headers = request.headers().clone();
    headers.remove(HOST);
    headers.extend(
        uri.authority()
            .and_then(|site| HeaderValue::from_str(site.as_str()).ok())
            .map(|site| (HOST, site)),
    );
    headers.insert(CONNECTION, HeaderValue::from_static("close"));
    let path = uri
        .path_and_query()
        .cloned()
        .map_or_else(Uri::default, Uri::from);
    rebuilt(request, path, headers)
}

/// HTTP/2 wants the whole address: it becomes `:scheme`, `:authority` and `:path`.
fn http2_request(request: &Request<Bytes>) -> Request<Full<Bytes>> {
    let mut headers = request.headers().clone();
    headers.remove(HOST);
    rebuilt(request, request.uri().clone(), headers)
}

fn rebuilt(request: &Request<Bytes>, uri: Uri, headers: HeaderMap) -> Request<Full<Bytes>> {
    let mut rebuilt = Request::new(Full::new(request.body().clone()));
    *rebuilt.method_mut() = request.method().clone();
    *rebuilt.uri_mut() = uri;
    *rebuilt.headers_mut() = headers;
    rebuilt
}

fn broken(_: hyper::Error) -> Failed {
    Failed::Source(interrupted())
}

fn connect_error(failure: Failure) -> SourceError {
    if failure.code == "network.unreachable" {
        interrupted()
    } else {
        SourceError::Permanent(failure)
    }
}

/// An invalid certificate is refused for good; a broken handshake is tried again.
fn tls_error(error: std::io::Error) -> SourceError {
    let inner = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match inner {
        Some(rustls::Error::InvalidCertificate(_)) => {
            SourceError::Permanent(Failure::new("tls.invalid"))
        }
        Some(_) => SourceError::Permanent(Failure::new("tls.failed")),
        None => interrupted(),
    }
}

/// The connection broke: worth another try.
pub fn interrupted() -> SourceError {
    SourceError::Transient {
        retry_after_secs: None,
    }
}

/// The address is not one this client can open.
pub fn bad_link() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_link"))
}
