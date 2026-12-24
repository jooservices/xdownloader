//! One `POST` of JSON over one connection of a lane, over TLS when the address is `https`.
use super::AiError;
use bytes::Bytes;
use futures_util::TryFutureExt;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, Uri,
    body::Incoming,
    client::conn::http1,
    header::{CONTENT_TYPE, HOST, HeaderName, HeaderValue},
};
use hyper_util::rt::TokioIo;
use rustls::{
    ClientConfig, RootCertStore,
    pki_types::{CertificateDer, ServerName},
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    time::timeout,
};
use tokio_rustls::TlsConnector;
use url::Url;
use xd_core::{
    control::Stop,
    lane::{Endpoint, Lane},
    source::Purpose,
};
use xd_net_kit::connect;

/// No answer after this long is `assist.unreachable`.
const LIMIT: Duration = Duration::from_secs(60);
/// An answer is read up to this size.
const MAX_BODY: usize = 16 * 1024 * 1024;

/// Sends requests over the streams of a lane.
pub(crate) struct Client {
    lane: Arc<dyn Lane>,
    tls: Arc<ClientConfig>,
    purpose: Purpose,
}

impl Client {
    /// Trusts the certificates of the system.
    pub(crate) fn new(lane: Arc<dyn Lane>, purpose: Purpose) -> Self {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        Self {
            lane,
            tls: Arc::new(config(roots)),
            purpose,
        }
    }

    /// Who chose the address: the user for an address of the settings, a page for a fixed one.
    pub(crate) fn with_purpose(mut self, purpose: Purpose) -> Self {
        self.purpose = purpose;
        self
    }

    /// Trusts only this certificate (DER).
    pub(crate) fn trusting(mut self, certificate: &[u8]) -> Result<Self, AiError> {
        let mut roots = RootCertStore::empty();
        roots
            .add(CertificateDer::from(certificate.to_vec()))
            .map_err(|_| AiError::BadAnswer)?;
        self.tls = Arc::new(config(roots));
        Ok(self)
    }

    /// Sends `body` as JSON to `link` and returns the JSON of a successful answer. Ends when
    /// `stop` fires or after 60 seconds.
    pub(crate) async fn post(
        &self,
        link: &str,
        headers: &[(HeaderName, String)],
        body: &Value,
        mut stop: Stop,
    ) -> Result<Value, AiError> {
        tokio::select! {
            () = stop.wait() => Err(AiError::Unreachable),
            done = timeout(LIMIT, self.round_trip(link, headers, body)) => {
                done.unwrap_or(Err(AiError::Unreachable))
            }
        }
    }

    async fn round_trip(
        &self,
        link: &str,
        headers: &[(HeaderName, String)],
        body: &Value,
    ) -> Result<Value, AiError> {
        let link = Url::parse(link).map_err(|_| AiError::Unreachable)?;
        let host = link
            .host_str()
            .unwrap_or_default()
            .trim_matches(['[', ']'])
            .to_owned();
        let to = Endpoint {
            host: host.clone(),
            port: link.port_or_known_default().unwrap_or_default(),
        };
        let stream = connect(&*self.lane, &to, self.purpose)
            .await
            .map_err(|_| AiError::Unreachable)?;
        let request = build(&link, headers, body)?;
        let response = if link.scheme() == "https" {
            let name = ServerName::try_from(host).map_err(|_| AiError::Unreachable)?;
            let tls = TlsConnector::from(Arc::clone(&self.tls))
                .connect(name, stream)
                .await
                .map_err(|_| AiError::Unreachable)?;
            exchange(tls, request).await
        } else {
            exchange(stream, request).await
        };
        let response = response.map_err(|_| AiError::Unreachable)?;
        let status = response.status().as_u16();
        let bytes = Limited::new(response.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|_| AiError::Unreachable)?
            .to_bytes();
        interpret(status, &bytes)
    }
}

fn config(roots: RootCertStore) -> ClientConfig {
    let mut config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    config
}

fn build(
    link: &Url,
    headers: &[(HeaderName, String)],
    body: &Value,
) -> Result<Request<Full<Bytes>>, AiError> {
    let mut request = Request::new(Full::new(Bytes::from(body.to_string())));
    *request.method_mut() = Method::POST;
    *request.uri_mut() = link.path().parse::<Uri>().unwrap_or_default();
    let authority = format!(
        "{}{}",
        link.host_str().unwrap_or_default(),
        link.port()
            .map_or_else(String::new, |port| format!(":{port}"))
    );
    let head = request.headers_mut();
    head.insert(
        HOST,
        HeaderValue::from_str(&authority).unwrap_or(HeaderValue::from_static("")),
    );
    head.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    for (name, value) in headers {
        head.insert(name.clone(), header_value(value)?);
    }
    Ok(request)
}

/// A value of a header; a key with a line break in it is no key.
fn header_value(text: &str) -> Result<HeaderValue, AiError> {
    HeaderValue::from_str(text).map_err(|_| AiError::Refused(401))
}

async fn exchange<S>(
    io: S,
    request: Request<Full<Bytes>>,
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

/// What a status and its body mean.
fn interpret(status: u16, body: &[u8]) -> Result<Value, AiError> {
    match status {
        200..=299 => serde_json::from_slice(body).map_err(|_| AiError::BadAnswer),
        429 => Err(AiError::Limit),
        other => Err(AiError::Refused(other)),
    }
}
