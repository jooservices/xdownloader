//! One `PROPFIND` with `Depth: 1`: the entries of a folder.

use crate::multistatus::{bad_failure, read_multistatus};
use bytes::Bytes;
use http_body_util::{BodyExt, Limited};
use hyper::{
    HeaderMap, Method, Request as HttpRequest, StatusCode, Uri,
    header::{CONTENT_TYPE, HeaderName, HeaderValue, RETRY_AFTER},
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use url::Url;
use xd_core::{
    control::Failure,
    lane::Lane,
    source::{Request, SourceError, TransientReason},
};
use xd_net_kit::{Client, ListedEntry};

/// The most a folder answer may hold: more is not a folder list.
const MOST: usize = 16 * 1024 * 1024;

const ASK: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<propfind xmlns="DAV:"><prop><resourcetype/><getcontentlength/><getlastmodified/></prop></propfind>"#;

/// Everything but the characters that a path keeps as they are.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// The entries inside `path`, not the folder itself.
pub(crate) async fn entries(
    client: &Client,
    at: &Request,
    base: &Url,
    path: &str,
    lane: &dyn Lane,
) -> Result<Vec<ListedEntry>, SourceError> {
    let request = propfind(at, base, path);
    let response = client.send(lane, request).await?;
    check_status(response.status(), response.headers())?;
    let body = Limited::new(response.into_body(), MOST)
        .collect()
        .await
        .map_err(|_| SourceError::Permanent(bad_failure()))?
        .to_bytes();
    let text = String::from_utf8_lossy(&body);
    let all = read_multistatus(&text, base).map_err(SourceError::Permanent)?;
    let folder = path.trim_end_matches('/');
    Ok(all
        .into_iter()
        .filter(|entry| entry.path != folder)
        .collect())
}

/// The address without name and password, which never leave with a request.
fn address(base: &Url, path: &str) -> String {
    let port = base
        .port()
        .map_or_else(String::new, |port| format!(":{port}"));
    let encoded = path
        .split('/')
        .map(|part| utf8_percent_encode(part, SEGMENT).to_string())
        .collect::<Vec<_>>()
        .join("/");
    let slash = if encoded.starts_with('/') { "" } else { "/" };
    format!(
        "{}://{}{port}{slash}{encoded}",
        base.scheme(),
        base.host_str().unwrap_or_default()
    )
}

fn propfind(at: &Request, base: &Url, path: &str) -> HttpRequest<Bytes> {
    let mut request = HttpRequest::new(Bytes::from_static(ASK.as_bytes()));
    *request.method_mut() = Method::from_bytes(b"PROPFIND").unwrap_or_default();
    *request.uri_mut() = address(base, path).parse::<Uri>().unwrap_or_default();
    request.extensions_mut().insert(at.purpose);
    let headers = request.headers_mut();
    for (name, value) in &at.headers {
        let name = HeaderName::from_bytes(name.as_bytes());
        let value = HeaderValue::from_str(value);
        if let (Ok(name), Ok(value)) = (name, value) {
            headers.append(name, value);
        }
    }
    headers.insert("depth", HeaderValue::from_static("1"));
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/xml; charset=utf-8"),
    );
    request
}

/// What a status means to a listing: only `207` carries one.
fn check_status(status: StatusCode, headers: &HeaderMap) -> Result<(), SourceError> {
    match status.as_u16() {
        207 => Ok(()),
        401 => Err(SourceError::AuthRequired),
        403 => Err(SourceError::Permanent(Failure::new("remote.denied"))),
        404 | 410 => Err(SourceError::Permanent(Failure::new("source.missing"))),
        429 | 503 => Err(SourceError::Transient {
            reason: TransientReason::ServerBusy,
            retry_after_secs: headers
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse().ok()),
        }),
        other => Err(SourceError::Permanent(
            Failure::new("source.refused").with("status", other),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::check_status;
    use hyper::{HeaderMap, StatusCode};
    use xd_core::source::{SourceError, TransientReason};

    #[test]
    fn busy_statuses_are_marked_server_busy() {
        for status in [
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert!(matches!(
                check_status(status, &HeaderMap::new()),
                Err(SourceError::Transient {
                    reason: TransientReason::ServerBusy,
                    ..
                })
            ));
        }
    }
}
