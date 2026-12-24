//! Asks for the first byte to learn name, size, date, type and version.
use crate::{
    HttpSource,
    fetch::{bad_response, check_status},
    name::file_name,
    open::content_range,
};
use httpdate::parse_http_date;
use hyper::{
    HeaderMap, StatusCode,
    header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, LAST_MODIFIED},
};
use std::time::UNIX_EPOCH;
use xd_core::{
    lane::Lane,
    resume::Validator,
    source::{Item, Probe, Request, SourceError},
};

pub(crate) async fn probe(
    source: &HttpSource,
    req: &Request,
    lane: &dyn Lane,
) -> Result<Probe, SourceError> {
    let fetched = source.fetch(req, "bytes=0-0", lane).await?;
    let headers = fetched.response.headers();
    let (size, resumable) = size_and_resume(fetched.response.status(), headers)?;
    let item = Item {
        name: file_name(headers, fetched.url.as_str()),
        size,
        validator: validator(headers),
        modified: modified(headers),
        content_type: text(headers, CONTENT_TYPE.as_str()),
        digests: Vec::new(),
        mirrors: Vec::new(),
    };
    Ok(Probe {
        items: vec![item],
        resumable,
    })
}

/// Size of the file and whether parts can be asked for.
fn size_and_resume(
    status: StatusCode,
    headers: &HeaderMap,
) -> Result<(Option<u64>, bool), SourceError> {
    if let Some(size) = unsatisfied_size(status, headers) {
        return Ok((Some(size), false));
    }
    check_status(status, headers)?;
    if status != StatusCode::PARTIAL_CONTENT {
        return Ok((content_length(headers), accepts_ranges(headers)));
    }
    let range = text(headers, CONTENT_RANGE.as_str())
        .and_then(|value| content_range(&value))
        .filter(|range| range.start == 0)
        .ok_or_else(bad_response)?;
    Ok((range.size, true))
}

/// `416` with `bytes */0`: the file is empty, so there is no first byte.
fn unsatisfied_size(status: StatusCode, headers: &HeaderMap) -> Option<u64> {
    if status != StatusCode::RANGE_NOT_SATISFIABLE {
        return None;
    }
    text(headers, CONTENT_RANGE.as_str())?
        .trim()
        .strip_prefix("bytes */")?
        .parse()
        .ok()
}

fn accepts_ranges(headers: &HeaderMap) -> bool {
    text(headers, ACCEPT_RANGES.as_str())
        .is_some_and(|value| value.to_ascii_lowercase().contains("bytes"))
}

pub(crate) fn content_length(headers: &HeaderMap) -> Option<u64> {
    text(headers, CONTENT_LENGTH.as_str()).and_then(|value| value.trim().parse().ok())
}

/// The strong or weak `ETag`, otherwise `Last-Modified` as it was sent.
pub(crate) fn validator(headers: &HeaderMap) -> Option<Validator> {
    if let Some(tag) = text(headers, ETAG.as_str()) {
        let strong = !tag.starts_with("W/");
        return Some(Validator { value: tag, strong });
    }
    text(headers, LAST_MODIFIED.as_str()).map(|value| Validator {
        value,
        strong: false,
    })
}

/// `Last-Modified` as Unix time in milliseconds.
fn modified(headers: &HeaderMap) -> Option<i64> {
    let date = parse_http_date(&text(headers, LAST_MODIFIED.as_str())?).ok()?;
    let since = date.duration_since(UNIX_EPOCH).ok();
    since.and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
}

fn text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}
