//! Asks for the first byte to learn name, size, date, type and version.
use crate::{
    HttpSource,
    fetch::{bad_response, check_status},
    header::text,
    name::file_name,
    open::content_range,
    validator::{modified_at, validator},
};
use hyper::{
    HeaderMap, StatusCode,
    header::{ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE},
};
use xd_core::{
    lane::Lane,
    source::{Item, Probe, Request, SourceError},
};

pub(crate) async fn probe(
    source: &HttpSource,
    req: &Request,
    lane: &dyn Lane,
) -> Result<Probe, SourceError> {
    let fetched = source.fetch(req, "bytes=0-0", None, lane).await?;
    let headers = fetched.response.headers();
    let (size, resumable) = size_and_resume(fetched.response.status(), headers)?;
    let item = Item {
        name: file_name(headers, fetched.url.as_str()),
        size,
        validator: validator(headers),
        modified: modified_at(headers),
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
