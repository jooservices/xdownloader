//! A header of the server, read as text.
use hyper::HeaderMap;

/// The value of a header; `None` when it is missing or is not text.
pub(crate) fn text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}
