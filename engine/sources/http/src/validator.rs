//! The version and the date of a file, from the headers of the server.
use crate::header::text;
use httpdate::parse_http_date;
use hyper::{
    HeaderMap,
    header::{ETAG, LAST_MODIFIED},
};
use std::time::UNIX_EPOCH;
use xd_core::resume::Validator;

/// The `ETag`, otherwise `Last-Modified`, as the server sent it.
///
/// An `ETag` that starts with `W/` is weak. A date is never strong.
pub fn validator(headers: &HeaderMap) -> Option<Validator> {
    if let Some(tag) = text(headers, ETAG.as_str()) {
        let strong = !tag.starts_with("W/");
        return Some(Validator { value: tag, strong });
    }
    text(headers, LAST_MODIFIED.as_str()).map(|value| Validator {
        value,
        strong: false,
    })
}

/// `Last-Modified` as Unix time in milliseconds. `None` without it, or when it is no date
/// from 1970 on.
pub fn modified_at(headers: &HeaderMap) -> Option<i64> {
    let date = parse_http_date(&text(headers, LAST_MODIFIED.as_str())?).ok()?;
    let since = date.duration_since(UNIX_EPOCH).ok();
    since.and_then(|elapsed| i64::try_from(elapsed.as_millis()).ok())
}
