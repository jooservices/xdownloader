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
    HeaderMap, Request, Response, StatusCode, Uri,
    body::Incoming,
    client::conn::{http1, http2},
    header::{CONNECTION, HOST, HeaderValue},
};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName},
};
use std::{net::IpAddr, sync::Arc};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::TlsConnector;
use xd_core::{
    control::Failure,
    lane::{Endpoint, Lane, Stream},
    source::{Purpose, SourceError, TransientReason},
};

use crate::{
    connect, is_localhost, is_private,
    proxy::{Proxy, ResolvedKind, ResolvedProxy, resolve},
    refuse_private_host,
    session::Session,
    tls::{InsecureTls, insecure_config},
    tunnel::{http_connect, socks4_connect, socks5_connect},
};

/// The certificates the system trusts, each one in DER form.
#[must_use]
pub fn system_certificates() -> Vec<Vec<u8>> {
    rustls_native_certs::load_native_certs()
        .certs
        .into_iter()
        .map(|certificate| certificate.as_ref().to_vec())
        .collect()
}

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
        roots.add_parsable_certificates(
            system_certificates()
                .into_iter()
                .map(CertificateDer::from)
                .collect::<Vec<_>>(),
        );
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
        let proxy = resolve_for(&request, &target)?;
        let first = self
            .attempt(lane, proxy.as_ref(), &target, &request, self.h2)
            .await;
        let last = match first {
            Err(Failed::Http2) if request.method().is_idempotent() => {
                self.attempt(lane, proxy.as_ref(), &target, &request, false)
                    .await
            }
            other => other,
        };
        last.map_err(Failed::into_source)
    }

    /// Opens one HTTP/1.1 connection for the address of `request` and sends nothing. Lane,
    /// purpose, proxy and TLS are the ones of [`Client::send`]; HTTP/2 is never offered.
    ///
    /// # Errors
    /// The same as [`Client::send`] before a request goes out.
    pub async fn session(
        &self,
        lane: &dyn Lane,
        request: &Request<Bytes>,
    ) -> Result<Session, SourceError> {
        let target = Target::of(request)?;
        let proxy = resolve_for(request, &target)?;
        let conn = self
            .connect_to(lane, proxy.as_ref(), &target, request, false)
            .await
            .map_err(Failed::into_source)?;
        Session::open(conn.io, conn.proxied).await
    }

    async fn attempt(
        &self,
        lane: &dyn Lane,
        proxy: Option<&ResolvedProxy>,
        target: &Target,
        request: &Request<Bytes>,
        offer_h2: bool,
    ) -> Result<Response<Incoming>, Failed> {
        let conn = self
            .connect_to(lane, proxy, target, request, offer_h2)
            .await?;
        exchange(conn, request).await
    }

    /// A connection to the address, through the proxy when there is one, with TLS when the
    /// address is `https`. Nothing is sent over it.
    async fn connect_to(
        &self,
        lane: &dyn Lane,
        proxy: Option<&ResolvedProxy>,
        target: &Target,
        request: &Request<Bytes>,
        offer_h2: bool,
    ) -> Result<Conn, Failed> {
        match proxy {
            Some(resolved) => {
                self.connect_proxied(lane, resolved, target, request, offer_h2)
                    .await
            }
            None => {
                let stream = connect(lane, &target.endpoint, target.purpose)
                    .await
                    .map_err(|failure| Failed::Source(connect_error(failure)))?;
                self.finish_stream(stream, target, request, offer_h2).await
            }
        }
    }

    async fn connect_proxied(
        &self,
        lane: &dyn Lane,
        proxy: &ResolvedProxy,
        target: &Target,
        request: &Request<Bytes>,
        offer_h2: bool,
    ) -> Result<Conn, Failed> {
        let stream = connect(lane, &proxy.endpoint, Purpose::User)
            .await
            .map_err(|failure| Failed::Source(proxy_connect_error(failure)))?;
        match proxy.kind {
            ResolvedKind::Http => {
                self.over_http_proxy(stream, target, request, offer_h2)
                    .await
            }
            ResolvedKind::Https => {
                let name = ServerName::try_from(proxy.endpoint.host.clone()).map_err(|_| {
                    Failed::Source(SourceError::Permanent(Failure::new("proxy.refused")))
                })?;
                let tls = TlsConnector::from(Arc::clone(&self.http1))
                    .connect(name, stream)
                    .await
                    .map_err(|error| Failed::Source(tls_error(error)))?;
                self.over_http_proxy(tls, target, request, offer_h2).await
            }
            ResolvedKind::Socks5 => {
                let tunnel = socks5_connect(stream, &target.endpoint)
                    .await
                    .map_err(Failed::Source)?;
                self.finish_stream(tunnel, target, request, offer_h2).await
            }
            ResolvedKind::Socks4 => {
                let tunnel = socks4_connect(stream, &target.endpoint)
                    .await
                    .map_err(Failed::Source)?;
                self.finish_stream(tunnel, target, request, offer_h2).await
            }
        }
    }

    async fn over_http_proxy<S>(
        &self,
        stream: S,
        target: &Target,
        request: &Request<Bytes>,
        offer_h2: bool,
    ) -> Result<Conn, Failed>
    where
        S: Stream + 'static,
    {
        if !target.secure {
            return Ok(Conn {
                io: Box::new(stream),
                h2: false,
                proxied: true,
            });
        }
        let tunnel = http_connect(stream, &target.endpoint)
            .await
            .map_err(Failed::Source)?;
        self.finish_stream(tunnel, target, request, offer_h2).await
    }

    async fn finish_stream<S>(
        &self,
        stream: S,
        target: &Target,
        request: &Request<Bytes>,
        offer_h2: bool,
    ) -> Result<Conn, Failed>
    where
        S: Stream + 'static,
    {
        if !target.secure {
            return Ok(Conn {
                io: Box::new(stream),
                h2: false,
                proxied: false,
            });
        }
        let config = self.tls_for(request, offer_h2);
        let tls = TlsConnector::from(config)
            .connect(target.name.clone(), stream)
            .await
            .map_err(|error| Failed::Source(tls_error(error)))?;
        let h2 = matches!(tls.get_ref().1.alpn_protocol(), Some(b"h2"));
        Ok(Conn {
            io: Box::new(tls),
            h2,
            proxied: false,
        })
    }

    fn tls_for(&self, request: &Request<Bytes>, offer_h2: bool) -> Arc<ClientConfig> {
        if request.extensions().get::<InsecureTls>().is_some() {
            let protocols: &[&[u8]] = if offer_h2 {
                &[b"h2", b"http/1.1"]
            } else {
                &[b"http/1.1"]
            };
            return insecure_config(protocols);
        }
        Arc::clone(if offer_h2 {
            &self.offering
        } else {
            &self.http1
        })
    }
}

fn resolve_for(
    request: &Request<Bytes>,
    target: &Target,
) -> Result<Option<ResolvedProxy>, SourceError> {
    let Some(proxy) = request.extensions().get::<Proxy>() else {
        return Ok(None);
    };
    let scheme = if target.secure { "https" } else { "http" };
    let resolved = resolve(proxy, scheme, &target.endpoint.host, target.endpoint.port)
        .map_err(SourceError::Permanent)?;
    if resolved.is_some() {
        refuse_private_host(&target.endpoint.host, target.purpose)
            .map_err(SourceError::Permanent)?;
    }
    Ok(resolved)
}

pub(crate) fn is_private_host(host: &str) -> bool {
    is_localhost(host) || host.parse::<IpAddr>().is_ok_and(is_private)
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

/// A connection that is ready for a request.
struct Conn {
    io: Box<dyn Stream>,
    h2: bool,
    /// Plain HTTP through an HTTP proxy: the request has the absolute form.
    proxied: bool,
}

async fn exchange(conn: Conn, request: &Request<Bytes>) -> Result<Response<Incoming>, Failed> {
    if conn.proxied {
        let response = over_http1(conn.io, http1_proxy_request(request, CLOSE))
            .await
            .map_err(broken)?;
        return proxy_checked(response).map_err(Failed::Source);
    }
    if conn.h2 {
        over_http2(conn.io, http2_request(request))
            .await
            .map_err(|_| Failed::Http2)
    } else {
        over_http1(conn.io, http1_request(request, CLOSE))
            .await
            .map_err(broken)
    }
}

/// The proxy asked for a sign-in, which this client does not give.
pub(crate) fn proxy_checked(
    response: Response<Incoming>,
) -> Result<Response<Incoming>, SourceError> {
    if response.status() == StatusCode::PROXY_AUTHENTICATION_REQUIRED {
        return Err(SourceError::Permanent(Failure::new("proxy.sign_in")));
    }
    Ok(response)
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

/// The value of `Connection` of a request that is the only one of its connection.
pub(crate) const CLOSE: &str = "close";
/// The value of `Connection` of a request of a session.
pub(crate) const KEEP_ALIVE: &str = "keep-alive";

/// HTTP/1.1 wants the path only and the site in `Host`.
pub(crate) fn http1_request(
    request: &Request<Bytes>,
    connection: &'static str,
) -> Request<Full<Bytes>> {
    let uri = request.uri();
    let headers = http1_headers(request, connection);
    let path = uri
        .path_and_query()
        .cloned()
        .map_or_else(Uri::default, Uri::from);
    rebuilt(request, path, headers)
}

/// Plain HTTP over an HTTP proxy uses absolute-form URI (`http://host[:port]/path[?query]`).
pub(crate) fn http1_proxy_request(
    request: &Request<Bytes>,
    connection: &'static str,
) -> Request<Full<Bytes>> {
    let headers = http1_headers(request, connection);
    let uri = request.uri();
    let absolute = if uri.path_and_query().is_some() {
        uri.clone()
    } else {
        format!("{uri}/")
            .parse::<Uri>()
            .unwrap_or_else(|_| uri.clone())
    };
    rebuilt(request, absolute, headers)
}

fn http1_headers(request: &Request<Bytes>, connection: &'static str) -> HeaderMap {
    let uri = request.uri();
    let mut headers = request.headers().clone();
    headers.remove(HOST);
    headers.extend(
        uri.authority()
            .and_then(|site| HeaderValue::from_str(site.as_str()).ok())
            .map(|site| (HOST, site)),
    );
    headers.insert(CONNECTION, HeaderValue::from_static(connection));
    headers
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

/// A failed connection as the engine reports it: unreachable is worth another try, any other
/// code is final.
pub fn connect_error(failure: Failure) -> SourceError {
    if failure.code == "network.unreachable" {
        interrupted()
    } else {
        SourceError::Permanent(failure)
    }
}

fn proxy_connect_error(failure: Failure) -> SourceError {
    match failure.code.as_str() {
        "network.unreachable" => interrupted(),
        "network.refused" => SourceError::Permanent(Failure::new("proxy.refused")),
        _ => SourceError::Permanent(failure),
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
        reason: TransientReason::Interrupted,
        retry_after_secs: None,
    }
}

/// The address is not one this client can open.
pub fn bad_link() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_link"))
}

#[cfg(test)]
mod tests {
    use super::interrupted;
    use xd_core::source::{SourceError, TransientReason};

    #[test]
    fn transport_failures_are_interrupted() {
        assert!(matches!(
            interrupted(),
            SourceError::Transient {
                reason: TransientReason::Interrupted,
                retry_after_secs: None,
            }
        ));
    }
}
