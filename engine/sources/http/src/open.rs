//! Sends one range and reports what really came.
use crate::{
    HttpSource,
    fetch::{bad_response, check_status},
    probe::content_length,
    validator::{if_range, validator},
};
use async_trait::async_trait;
use futures_util::StreamExt;
use http_body_util::BodyStream;
use hyper::{HeaderMap, body::Incoming, header::CONTENT_RANGE};
use std::ops::Range;
use xd_core::{
    lane::Lane,
    resume::Validator,
    source::{ByteStream, Item, Opened, RangedSource, Request, SourceError},
};
use xd_net_kit::interrupted;

/// A part of a file as the server tells it in `Content-Range`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentRange {
    /// First byte.
    pub start: u64,
    /// Byte after the last one, although the header counts the last byte itself.
    pub end: u64,
    /// Size of the whole file; `None` when the server writes `*`.
    pub size: Option<u64>,
}

/// Reads `bytes 0-0/1000`. `None` for anything else, also for a range that contradicts itself.
pub fn content_range(value: &str) -> Option<ContentRange> {
    let rest = value.trim().strip_prefix("bytes ")?;
    let (span, total) = rest.split_once('/')?;
    let (first, last) = span.split_once('-')?;
    let start: u64 = first.parse().ok()?;
    let end = last.parse::<u64>().ok()?.checked_add(1)?;
    let size = match total {
        "*" => None,
        number => Some(number.parse::<u64>().ok()?),
    };
    (start < end && size.is_none_or(|size| end <= size)).then_some(ContentRange {
        start,
        end,
        size,
    })
}

#[async_trait]
impl RangedSource for HttpSource {
    async fn open(
        &self,
        req: &Request,
        item: &Item,
        range: Range<u64>,
        lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        if range.start >= range.end {
            return Ok(empty(range.start));
        }
        let wanted = format!("bytes={}-{}", range.start, range.end - 1);
        // The first range has nothing before it that a new version could spoil.
        let version = item.validator.as_ref().filter(|_| range.start > 0);
        let fetched = self
            .fetch(req, &wanted, version.and_then(if_range), lane)
            .await?;
        let status = fetched.response.status();
        check_status(status, fetched.response.headers())?;
        let headers = fetched.response.headers().clone();
        let (start, size) = position(status.as_u16(), &headers)?;
        let version = validator(&headers);
        same_version(item.validator.as_ref(), version.as_ref())?;
        Ok(Opened {
            stream: byte_stream(fetched.response.into_body()),
            start,
            size,
            validator: version,
        })
    }
}

fn empty(start: u64) -> Opened {
    Opened {
        stream: futures_util::stream::empty().boxed(),
        start,
        size: None,
        validator: None,
    }
}

/// Where the data starts and how big the file is: from `Content-Range`, or the whole file.
fn position(status: u16, headers: &HeaderMap) -> Result<(u64, Option<u64>), SourceError> {
    if status != 206 {
        return Ok((0, content_length(headers)));
    }
    let range = headers
        .get(CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(content_range)
        .ok_or_else(bad_response)?;
    Ok((range.start, range.size))
}

fn same_version(old: Option<&Validator>, new: Option<&Validator>) -> Result<(), SourceError> {
    match (old, new) {
        (Some(old), Some(new)) if old.value != new.value => Err(SourceError::Changed),
        _ => Ok(()),
    }
}

fn byte_stream(body: Incoming) -> ByteStream {
    BodyStream::new(body)
        .filter_map(|frame| async move {
            match frame {
                Ok(frame) => frame.into_data().ok().map(Ok),
                Err(_) => Some(Err(interrupted())),
            }
        })
        .boxed()
}
