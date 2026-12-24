//! One request over a lane: connect through net-kit, secure with TLS, follow redirects.
use crate::HttpSource;
use bytes::Bytes;
use http_body_util::Full;
use hyper::{
    HeaderMap, Method, Request as HttpRequest, Response, StatusCode, Uri,
    body::Incoming,
    header::{
        ACCEPT_ENCODING, CONNECTION, HOST, HeaderName, HeaderValue, LOCATION, RANGE, RETRY_AFTER,
        USER_AGENT,
    },
};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use std::time::SystemTime;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio_rustls::TlsConnector;
use url::Url;
use xd_core::{
    control::Failure,
    lane::{Endpoint, Lane},
    source::{Purpose, Request, SourceError},
};
use xd_net_kit::{connect, next_hop};

/// The answer that ended the redirects, and the address it came from.
pub(crate) struct Fetched {
    pub(crate) response: Response<Incoming>,
    pub(crate) url: Url,
}

/// What is sent to one address.
struct Plan<'a> {
    url: &'a Url,
    method: &'a Method,
    headers: &'a [(String, String)],
    body: &'a Bytes,
    range: &'a str,
}

/// Headers the source sets itself, so the ones of the browser never replace them.
const OWN_HEADERS: [&str; 6] = [
    "host",
    "range",
    "accept-encoding",
    "connection",
    "content-length",
    "transfer-encoding",
];

impl HttpSource {
    /// Sends `req` with `Range: range` and follows redirects, at most ten.
    pub(crate) async fn fetch(
        &self,
        req: &Request,
        range: &str,
        lane: &dyn Lane,
    ) -> Result<Fetched, SourceError> {
        let mut url = Url::parse(&req.link).map_err(|_| bad_link())?;
        let mut method = Method::from_bytes(req.method.as_bytes()).unwrap_or(Method::GET);
        let mut headers = req.headers.clone();
        let mut body = req.body.clone().unwrap_or_default();
        let mut hop = 0;
        loop {
            let plan = Plan {
                url: &url,
                method: &method,
                headers: &headers,
                body: &body,
                range,
            };
            let response = self.send_once(lane, req.purpose, &plan).await?;
            let status = response.status();
            let Some(location) = redirect_location(&response) else {
                return Ok(Fetched { response, url });
            };
            let (next, kept) =
                next_hop(&url, &location, &headers, hop).map_err(SourceError::Permanent)?;
            if !keeps_method(status) {
                method = Method::GET;
                body = Bytes::new();
            }
            (url, headers, hop) = (next, kept, hop + 1);
        }
    }

    async fn send_once(
        &self,
        lane: &dyn Lane,
        purpose: Purpose,
        plan: &Plan<'_>,
    ) -> Result<Response<Incoming>, SourceError> {
        let secure = match plan.url.scheme() {
            "http" => false,
            "https" => true,
            _ => return Err(bad_link()),
        };
        let request = build_request(plan);
        let host = plan
            .url
            .host_str()
            .unwrap_or_default()
            .trim_start_matches('[')
            .trim_end_matches(']');
        let name = ServerName::try_from(host.to_owned()).map_err(|_| bad_link())?;
        let port = plan.url.port_or_known_default().unwrap_or_default();
        let to = Endpoint {
            host: host.to_owned(),
            port,
        };
        let stream = connect(lane, &to, purpose).await.map_err(connect_error)?;
        if secure {
            let connector = TlsConnector::from(self.tls.clone());
            let tls = connector.connect(name, stream).await.map_err(tls_error)?;
            exchange(tls, request).await
        } else {
            exchange(stream, request).await
        }
    }
}

async fn exchange<S>(
    io: S,
    request: HttpRequest<Full<Bytes>>,
) -> Result<Response<Incoming>, SourceError>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(io))
        .await
        .map_err(interrupted_by)?;
    tokio::spawn(connection);
    sender.send_request(request).await.map_err(interrupted_by)
}

fn build_request(plan: &Plan<'_>) -> HttpRequest<Full<Bytes>> {
    let mut target = plan.url.path().to_owned();
    if let Some(query) = plan.url.query() {
        target = format!("{target}?{query}");
    }
    let mut request = HttpRequest::new(Full::new(plan.body.clone()));
    *request.method_mut() = plan.method.clone();
    // The address of `Url` is already encoded, so the parser of `Uri` never refuses it.
    *request.uri_mut() = target.parse::<Uri>().unwrap_or_default();
    *request.headers_mut() = request_headers(plan);
    request
}

fn request_headers(plan: &Plan<'_>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in plan.headers {
        if OWN_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            continue;
        }
        let name = HeaderName::from_bytes(name.as_bytes());
        let value = HeaderValue::from_str(value);
        if let (Ok(name), Ok(value)) = (name, value) {
            headers.append(name, value);
        }
    }
    let agent = concat!("xdownloader/", env!("CARGO_PKG_VERSION"));
    headers
        .entry(USER_AGENT)
        .or_insert(HeaderValue::from_static(agent));
    headers.extend(host_header(plan.url).map(|host| (HOST, host)));
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers.insert(CONNECTION, HeaderValue::from_static("close"));
    headers.extend(
        HeaderValue::from_str(plan.range)
            .ok()
            .map(|range| (RANGE, range)),
    );
    headers
}

/// Name of the site, with the port when it is not the usual one.
fn host_header(url: &Url) -> Option<HeaderValue> {
    let host = url.host_str().unwrap_or_default();
    let value = url
        .port()
        .map_or_else(|| host.to_owned(), |port| format!("{host}:{port}"));
    HeaderValue::from_str(&value).ok()
}

fn redirect_location(response: &Response<Incoming>) -> Option<String> {
    let redirect = matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308);
    let location = response.headers().get(LOCATION)?;
    redirect.then(|| String::from_utf8_lossy(location.as_bytes()).into_owned())
}

/// 307 and 308 send the same request again; the others ask again with `GET`.
fn keeps_method(status: StatusCode) -> bool {
    matches!(status.as_u16(), 307 | 308)
}

/// What a status means to a download.
pub(crate) fn check_status(status: StatusCode, headers: &HeaderMap) -> Result<(), SourceError> {
    match status.as_u16() {
        200 | 206 => Ok(()),
        401 => Err(SourceError::AuthRequired),
        404 | 410 => Err(SourceError::Permanent(Failure::new("source.missing"))),
        429 | 503 => Err(SourceError::Transient {
            retry_after_secs: retry_after(headers),
        }),
        other => Err(SourceError::Permanent(
            Failure::new("source.refused").with("status", other),
        )),
    }
}

/// `Retry-After` as seconds: a number, or a date counted from now.
fn retry_after(headers: &HeaderMap) -> Option<u64> {
    let raw = headers.get(RETRY_AFTER)?;
    let value = String::from_utf8_lossy(raw.as_bytes());
    let value = value.trim();
    value.parse().ok().or_else(|| {
        let date = httpdate::parse_http_date(value).ok()?;
        Some(
            date.duration_since(SystemTime::now())
                .map_or(0, |wait| wait.as_secs()),
        )
    })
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

fn interrupted_by(_: hyper::Error) -> SourceError {
    interrupted()
}

/// The connection broke.
pub(crate) fn interrupted() -> SourceError {
    SourceError::Transient {
        retry_after_secs: None,
    }
}

fn bad_link() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_link"))
}

/// The server answered something that cannot be right, for example `206` without a range.
pub(crate) fn bad_response() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_response"))
}
