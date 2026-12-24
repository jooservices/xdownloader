//! One object: what it is (the first byte asked for) and a range of it.
use crate::{
    S3,
    wire::{Reply, interrupted},
};
use async_trait::async_trait;
use futures_util::StreamExt;
use http_body_util::BodyStream;
use hyper::{
    HeaderMap,
    header::{CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, LAST_MODIFIED},
};
use std::{ops::Range, time::UNIX_EPOCH};
use xd_core::{
    control::Failure,
    lane::Lane,
    resume::Validator,
    source::{ByteStream, Item, Opened, Probe, RangedSource, Request, SourceError},
};

/// Where the data of an answer starts, and the size of the whole object.
struct Place {
    start: u64,
    size: Option<u64>,
}

/// `bytes 0-0/1000` as the start and the size; `bytes */0` as an empty object.
fn place(headers: &HeaderMap, status: u16) -> Option<Place> {
    if status != 206 {
        let length = text(headers, CONTENT_LENGTH.as_str());
        let size = length.and_then(|length| length.trim().parse().ok());
        return Some(Place { start: 0, size });
    }
    let value = text(headers, CONTENT_RANGE.as_str())?;
    let (span, total) = value.trim().strip_prefix("bytes ")?.split_once('/')?;
    let start = span.split_once('-')?.0.parse().ok()?;
    Some(Place {
        start,
        size: total.parse().ok(),
    })
}

fn text(headers: &HeaderMap, name: &str) -> Option<String> {
    let value = headers.get(name)?;
    Some(String::from_utf8_lossy(value.as_bytes()).into_owned())
}

/// The `ETag` as the version; it is strong unless it starts with `W/`.
fn version(headers: &HeaderMap) -> Option<Validator> {
    let value = text(headers, ETAG.as_str())?;
    let strong = !value.starts_with("W/");
    Some(Validator { value, strong })
}

/// `Last-Modified` as Unix milliseconds.
fn modified(headers: &HeaderMap) -> Option<i64> {
    let date = httpdate::parse_http_date(&text(headers, LAST_MODIFIED.as_str())?).ok()?;
    let since = date.duration_since(UNIX_EPOCH).unwrap_or_default();
    i64::try_from(since.as_millis()).ok()
}

/// The last part of the key is the name of the file.
fn name_of(key: &str) -> String {
    key.rsplit('/')
        .find(|part| !part.is_empty())
        .unwrap_or(key)
        .to_owned()
}

impl S3 {
    /// Asks for the first byte of the object, which tells size, version and date.
    pub(crate) async fn probe_object(
        &self,
        req: &Request,
        lane: &dyn Lane,
    ) -> Result<Probe, SourceError> {
        let target = self.target(req)?;
        let reply = self
            .fetch(req, &target, vec![range("bytes=0-0")], lane)
            .await;
        // `416`: an empty object has no first byte.
        let reply = match reply {
            Err(SourceError::Permanent(failure)) if failure.code == "range.unsatisfiable" => {
                return Ok(empty(&target.key));
            }
            other => other?,
        };
        let size = place(&reply.headers, reply.status).and_then(|place| place.size);
        let item = Item {
            name: name_of(&target.key),
            size,
            validator: version(&reply.headers),
            modified: modified(&reply.headers),
            content_type: text(&reply.headers, CONTENT_TYPE.as_str()),
            digests: Vec::new(),
            mirrors: Vec::new(),
        };
        Ok(Probe {
            items: vec![item],
            resumable: reply.status == 206,
        })
    }
}

fn range(value: &str) -> (String, String) {
    ("range".to_owned(), value.to_owned())
}

fn empty(key: &str) -> Probe {
    let item = Item {
        name: name_of(key),
        size: Some(0),
        validator: None,
        modified: None,
        content_type: None,
        digests: Vec::new(),
        mirrors: Vec::new(),
    };
    Probe {
        items: vec![item],
        resumable: false,
    }
}

#[async_trait]
impl RangedSource for S3 {
    async fn open(
        &self,
        req: &Request,
        item: &Item,
        range_wanted: Range<u64>,
        lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        if range_wanted.start >= range_wanted.end {
            return Ok(Opened {
                stream: futures_util::stream::empty().boxed(),
                start: range_wanted.start,
                size: None,
                validator: None,
            });
        }
        let target = self.target(req)?;
        let mut headers = vec![range(&format!(
            "bytes={}-{}",
            range_wanted.start,
            range_wanted.end - 1
        ))];
        // The first range has nothing before it that a new version could spoil.
        if let Some(old) = item
            .validator
            .as_ref()
            .filter(|old| old.strong && range_wanted.start > 0)
        {
            headers.push(("if-match".to_owned(), old.value.clone()));
        }
        let reply = self.fetch(req, &target, headers, lane).await?;
        let at = place(&reply.headers, reply.status).ok_or_else(bad_response)?;
        let new = version(&reply.headers);
        same_version(item.validator.as_ref(), new.as_ref())?;
        Ok(Opened {
            stream: byte_stream(reply),
            start: at.start,
            size: at.size,
            validator: new,
        })
    }
}

fn same_version(old: Option<&Validator>, new: Option<&Validator>) -> Result<(), SourceError> {
    match (old, new) {
        (Some(old), Some(new)) if old.value != new.value => Err(SourceError::Changed),
        _ => Ok(()),
    }
}

fn bad_response() -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_response"))
}

fn byte_stream(reply: Reply) -> ByteStream {
    BodyStream::new(reply.body)
        .filter_map(|frame| async move {
            match frame {
                Ok(frame) => frame.into_data().ok().map(Ok),
                Err(_) => Some(Err(interrupted())),
            }
        })
        .boxed()
}
