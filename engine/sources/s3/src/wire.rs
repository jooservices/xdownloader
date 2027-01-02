//! One `GET` over one connection of a lane, over TLS when the address is `https`, and what the
//! status of the answer means to a download.
use crate::{sign::authority, time::parse_iso, xml};
use bytes::Bytes;
use futures_util::TryFutureExt;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::{
    HeaderMap, Method, Request, Response, Uri,
    body::Incoming,
    client::conn::http1,
    header::{HOST, HeaderName, HeaderValue, RETRY_AFTER},
};
use hyper_util::rt::TokioIo;
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName},
};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::TlsConnector;
use url::Url;
use xd_core::{
    control::Failure,
    lane::{Endpoint, Lane},
    source::{Purpose, SourceError, TransientReason},
};
use xd_net_kit::connect;

/// The body of an error is read up to this size.
const ERROR_BODY: usize = 64 * 1024;

/// The answer to a request: the head, and the body that follows.
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Incoming,
}

/// Sends requests over the streams of a lane.
pub(crate) struct Client {
    tls: Arc<ClientConfig>,
}

impl Client {
    /// Trusts the certificates of the system.
    pub(crate) fn system() -> Self {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Self::with_roots(roots)
    }

    /// Trusts only this certificate (DER).
    pub(crate) fn trusting(certificate: &[u8]) -> Result<Self, rustls::Error> {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(certificate.to_vec()))?;
        Ok(Self::with_roots(roots))
    }

    fn with_roots(roots: RootCertStore) -> Self {
        let mut config = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Self {
            tls: Arc::new(config),
        }
    }

    /// `GET` with these headers. Redirects are not followed.
    pub(crate) async fn get(
        &self,
        lane: &dyn Lane,
        link: &Url,
        headers: &[(String, String)],
        purpose: Purpose,
    ) -> Result<Reply, SourceError> {
        let secure = link.scheme() == "https";
        let host = link.host_str().unwrap_or_default();
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let port = link.port_or_known_default().unwrap_or(443);
        let to = Endpoint {
            host: host.to_owned(),
            port,
        };
        let stream = connect(lane, &to, purpose).await.map_err(connect_error)?;
        let request = build(link, headers);
        let answer = if secure {
            let name = ServerName::try_from(host.to_owned()).map_err(|_| bad_link())?;
            let tls = TlsConnector::from(Arc::clone(&self.tls))
                .connect(name, stream)
                .await
                .map_err(tls_error)?;
            exchange(tls, request).await
        } else {
            exchange(stream, request).await
        };
        let response = answer.map_err(|_| interrupted())?;
        Ok(Reply {
            status: response.status().as_u16(),
            headers: response.headers().clone(),
            body: response.into_body(),
        })
    }
}

fn build(link: &Url, headers: &[(String, String)]) -> Request<Empty<Bytes>> {
    let mut request = Request::new(Empty::new());
    *request.method_mut() = Method::GET;
    let target = format!(
        "{}{}",
        link.path(),
        link.query()
            .map_or_else(String::new, |query| format!("?{query}"))
    );
    *request.uri_mut() = target.parse::<Uri>().unwrap_or_default();
    let host = HeaderValue::from_str(&authority(link)).unwrap_or(HeaderValue::from_static(""));
    request.headers_mut().insert(HOST, host);
    for (name, value) in headers {
        let pair = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        );
        if let (Ok(name), Ok(value)) = pair {
            request.headers_mut().insert(name, value);
        }
    }
    request
}

async fn exchange<S>(
    io: S,
    request: Request<Empty<Bytes>>,
) -> Result<Response<Incoming>, hyper::Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    http1::handshake(TokioIo::new(io))
        .and_then(|(mut sender, connection)| {
            tokio::spawn(connection);
            sender.send_request(request)
        })
        .await
}

/// The reply when the status is `200` or `206`; anything else is read and turned into the error
/// it means.
pub(crate) async fn checked(reply: Reply, now: i64) -> Result<Reply, SourceError> {
    if matches!(reply.status, 200 | 206) {
        return Ok(reply);
    }
    let text = read(reply.body, ERROR_BODY).await.unwrap_or_default();
    Err(refusal(reply.status, &reply.headers, &text, now))
}

/// The body as text, up to `limit` bytes; `None` when the connection broke or the body is longer.
pub(crate) async fn read(body: Incoming, limit: usize) -> Option<String> {
    let all = Limited::new(body, limit).collect().await.ok()?;
    Some(String::from_utf8_lossy(&all.to_bytes()).into_owned())
}

/// What a status, with the body that came with it, means to a download.
fn refusal(status: u16, headers: &HeaderMap, body: &str, now: i64) -> SourceError {
    match status {
        404 | 410 => SourceError::Permanent(Failure::new("source.missing")),
        412 => SourceError::Changed,
        416 => SourceError::Permanent(Failure::new("range.unsatisfiable")),
        403 => SourceError::Permanent(denied(body, now)),
        429 | 503 => SourceError::Transient {
            reason: TransientReason::ServerBusy,
            retry_after_secs: retry_after(headers),
        },
        500 | 502 | 504 => SourceError::Transient {
            reason: TransientReason::Interrupted,
            retry_after_secs: retry_after(headers),
        },
        other => SourceError::Permanent(Failure::new("source.refused").with("status", other)),
    }
}

/// `s3.clock` when the server says the clock is wrong, else `remote.denied`.
fn denied(body: &str, now: i64) -> Failure {
    if xml::first(body, "Code").as_deref() != Some("RequestTimeTooSkewed") {
        return Failure::new("remote.denied");
    }
    let failure = Failure::new("s3.clock");
    let ours = xml::first(body, "RequestTime")
        .and_then(|text| parse_iso(&text))
        .unwrap_or(now * 1000);
    match xml::first(body, "ServerTime").and_then(|text| parse_iso(&text)) {
        Some(server) => failure.with("minutes", (ours - server).abs() / 60_000),
        None => failure,
    }
}

fn retry_after(headers: &HeaderMap) -> Option<u64> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?;
    value.trim().parse().ok()
}

fn connect_error(failure: Failure) -> SourceError {
    if failure.code == "network.unreachable" {
        interrupted()
    } else {
        SourceError::Permanent(failure)
    }
}

/// A certificate that is not valid is refused for good, and so is any other fault of TLS; an
/// error of the connection itself is tried again.
fn tls_error(error: std::io::Error) -> SourceError {
    let fault = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    let code = fault.map(|fault| match fault {
        rustls::Error::InvalidCertificate(_) => "tls.invalid",
        _ => "tls.failed",
    });
    code.map_or_else(interrupted, |code| {
        SourceError::Permanent(Failure::new(code))
    })
}

/// The address is no link of S3.
pub(crate) fn bad_link() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_link"))
}

/// The connection broke: worth another try.
pub(crate) fn interrupted() -> SourceError {
    SourceError::Transient {
        reason: TransientReason::Interrupted,
        retry_after_secs: None,
    }
}

#[cfg(test)]
mod tests {
    use super::refusal;
    use hyper::HeaderMap;
    use xd_core::source::{SourceError, TransientReason};

    #[test]
    fn busy_and_interrupted_statuses_have_distinct_reasons() {
        for status in [429, 503] {
            assert!(matches!(
                refusal(status, &HeaderMap::new(), "", 0),
                SourceError::Transient {
                    reason: TransientReason::ServerBusy,
                    ..
                }
            ));
        }
        for status in [500, 502, 504] {
            assert!(matches!(
                refusal(status, &HeaderMap::new(), "", 0),
                SourceError::Transient {
                    reason: TransientReason::Interrupted,
                    ..
                }
            ));
        }
    }
}
