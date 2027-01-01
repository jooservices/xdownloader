//! `GET /downloads/{id}/content`: the bytes of a file, also while it is not complete.
//!
//! A part that is on the disk is sent with `206`; a part that is not loaded yet is `416` with
//! `range.missing`. Only a finished file answers a request without `Range` with `200`.
use std::io;
use std::ops::Range;
use std::sync::Arc;

use axum::Extension;
use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, HeaderName, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use futures_util::stream::unfold;
use serde::Deserialize;
use utoipa::IntoParams;
use xd_api_kit::Problem;
use xd_core::control::{Snapshot, State};
use xd_core::files::{FileHandle, Place};
use xd_core::resume::{Mark, SavedPiece};

use super::wire::ProblemBody;
use super::{App, DEFAULT_ROOT};
use crate::transfer::{final_place, partial_place};

/// The bytes that are read from the disk and sent in one piece.
const CHUNK: u64 = 256 * 1024;

/// The part from the start of `wanted` that is on the disk: from `wanted.start` to the first
/// byte that is missing, and at most to `wanted.end`. `None` when the first byte is missing.
#[must_use]
pub fn available(pieces: &[SavedPiece], wanted: Range<u64>) -> Option<Range<u64>> {
    let mut end = wanted.start;
    for piece in pieces {
        let safe = piece.start.saturating_add(piece.done);
        if piece.start <= end && safe > end {
            end = safe;
        }
    }
    (end > wanted.start && wanted.end > wanted.start).then(|| wanted.start..end.min(wanted.end))
}

/// The bytes a `Range` header asks for, as a half open range. A header that this engine does not
/// understand (other units, several ranges, a first byte after the last) counts as no header.
fn asked(header: Option<&str>, size: Option<u64>) -> Option<Range<u64>> {
    let spec = header?.strip_prefix("bytes=")?;
    let (first, last) = spec.split_once('-')?;
    let end = |last: u64| last.saturating_add(1);
    match (first.parse::<u64>().ok(), last.parse::<u64>().ok(), size) {
        (Some(first), Some(last), _) if first <= last => Some(first..end(last)),
        (Some(first), None, _) if last.is_empty() => Some(first..size.unwrap_or(u64::MAX)),
        (None, Some(count), Some(size)) if first.is_empty() => {
            Some(size.saturating_sub(count)..size)
        }
        _ => None,
    }
}

/// How a browser may treat a file.
#[derive(Debug, PartialEq, Eq)]
struct Kind {
    /// The `Content-Type`.
    mime: &'static str,
    /// Audio, video and pictures play in the page; everything else, a document that can run
    /// scripts included, is only saved.
    plays: bool,
}

const KINDS: [(&str, &str); 24] = [
    ("jpg", "image/jpeg"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
    ("avif", "image/avif"),
    ("bmp", "image/bmp"),
    ("ico", "image/x-icon"),
    ("mp4", "video/mp4"),
    ("m4v", "video/mp4"),
    ("webm", "video/webm"),
    ("mkv", "video/x-matroska"),
    ("mov", "video/quicktime"),
    ("mp3", "audio/mpeg"),
    ("m4a", "audio/mp4"),
    ("ogg", "audio/ogg"),
    ("opus", "audio/ogg"),
    ("wav", "audio/wav"),
    ("flac", "audio/flac"),
    ("aac", "audio/aac"),
    ("svg", "image/svg+xml"),
    ("html", "text/html"),
    ("htm", "text/html"),
    ("pdf", "application/pdf"),
];

fn kind(name: &str) -> Kind {
    let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
    let mime = KINDS
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(extension))
        .map_or("application/octet-stream", |(_, mime)| *mime);
    // An SVG picture can hold scripts: it is a document.
    let media = ["audio/", "video/", "image/"]
        .iter()
        .any(|prefix| mime.starts_with(prefix));
    Kind {
        mime,
        plays: media && mime != "image/svg+xml",
    }
}

/// `UTF-8''` and the name with every byte that is not safe as `%XX`.
fn encoded(name: &str) -> String {
    let safe = |byte: &u8| byte.is_ascii_alphanumeric() || b"-._~".contains(byte);
    name.bytes()
        .map(|byte| {
            if safe(&byte) {
                char::from(byte).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// `attachment` with the name twice: plain for old programs and encoded for the others.
fn attachment(name: &str) -> String {
    let plain: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() && !"\"\\;".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "attachment; filename=\"{plain}\"; filename*=UTF-8''{}",
        encoded(name)
    )
}

pub(super) fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "file.missing")
}

/// The answer to a part that is not loaded: `416` and the size, when it is known.
fn not_loaded(size: Option<u64>) -> Response {
    let range = size.map(|size| (header::CONTENT_RANGE, format!("bytes */{size}")));
    let problem = Problem::new(StatusCode::RANGE_NOT_SATISFIABLE, "range.missing");
    (AppendHeaders(range), problem).into_response()
}

/// Where the file is and what of it is on the disk. A finished file is on the disk as a whole.
pub(super) struct Stored {
    pub(super) place: Place,
    pub(super) pieces: Vec<SavedPiece>,
    size: Option<u64>,
    /// The resume mark: the version and date of the file on the server.
    pub(super) mark: Option<Mark>,
}

impl App {
    /// The download of the user; `download.missing` when there is none.
    pub(super) async fn download(&self, id: &str) -> Result<Snapshot, Problem> {
        let found = self.desk.store.one(id).await?;
        found.ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "download.missing"))
    }

    pub(super) async fn stored(&self, download: &Snapshot) -> Result<Stored, Problem> {
        let done = download.state == State::Completed;
        let mut place = if done {
            final_place(download)
        } else {
            partial_place(download)
        };
        if place.root.is_empty() {
            place.root = DEFAULT_ROOT.to_owned();
        }
        let mark = if done {
            None
        } else {
            self.desk.store.mark(&download.id).await?
        };
        let pieces = if done {
            let size = download.size.unwrap_or(download.done);
            vec![SavedPiece {
                start: 0,
                end: size,
                done: size,
            }]
        } else {
            mark.as_ref()
                .map_or_else(Vec::new, |mark| mark.pieces.clone())
        };
        Ok(Stored {
            place,
            pieces,
            size: download.size,
            mark,
        })
    }
}

/// The bytes of `part` as a body, read piece by piece. A file that is shorter than it should be
/// ends the body with an error, so a client never takes the short answer for the whole one.
fn body(handle: Box<dyn FileHandle>, part: Range<u64>) -> Body {
    let end = part.end;
    let next = move |(handle, at): (Box<dyn FileHandle>, u64)| async move {
        if at >= end {
            return None;
        }
        let len = u32::try_from((end - at).min(CHUNK)).unwrap_or(u32::MAX);
        let read = handle
            .read_at(at, len)
            .await
            .ok()
            .filter(|bytes| !bytes.is_empty());
        match read {
            Some(bytes) => {
                let at = at + bytes.len() as u64;
                Some((Ok(bytes), (handle, at)))
            }
            None => Some((Err(io::Error::other("file.short")), (handle, end))),
        }
    };
    Body::from_stream(unfold((handle, part.start), next))
}

/// What the browser is told about the bytes.
fn headers(
    name: &str,
    part: &Range<u64>,
    whole: bool,
    size: Option<u64>,
) -> Vec<(HeaderName, String)> {
    let kind = kind(name);
    let mut all = vec![
        (header::CONTENT_TYPE, kind.mime.to_owned()),
        (header::ACCEPT_RANGES, "bytes".to_owned()),
        (header::CONTENT_LENGTH, (part.end - part.start).to_string()),
    ];
    if !whole {
        let total = size.map_or_else(|| "*".to_owned(), |size| size.to_string());
        let range = format!("bytes {}-{}/{total}", part.start, part.end - 1);
        all.push((header::CONTENT_RANGE, range));
    }
    if !kind.plays {
        all.push((header::CONTENT_DISPOSITION, attachment(name)));
        all.push((header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_owned()));
    }
    all
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct Asked {
    /// A file inside an archive; not supported yet.
    path: Option<String>,
}

/// The content of a file, or a part of it.
#[utoipa::path(
    get,
    path = "/downloads/{id}/content",
    params(("id" = String, Path), ("Range" = Option<String>, Header), Asked),
    responses(
        (status = 200, description = "Done", content_type = "application/octet-stream", body = String),
        (status = 206, description = "A part", content_type = "application/octet-stream", body = String),
        (status = 401, description = "access.no_key", body = ProblemBody),
        (status = 403, description = "access.denied", body = ProblemBody),
        (status = 404, description = "file.missing", body = ProblemBody),
        (status = 416, description = "range.missing", body = ProblemBody),
    ),
)]
pub(super) async fn read(
    Extension(app): Extension<Arc<App>>,
    Path(id): Path<String>,
    Query(asked_path): Query<Asked>,
    headers_in: HeaderMap,
) -> Result<Response, Problem> {
    let download = app.download(&id).await?;
    if asked_path.path.is_some() {
        return Err(missing());
    }
    let stored = app.stored(&download).await?;
    let range = headers_in
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| asked(Some(value), stored.size));
    let all = 0..stored.size.unwrap_or(u64::MAX);
    let wanted = range.clone().unwrap_or(all);
    let Some(part) = available(&stored.pieces, wanted) else {
        return Ok(not_loaded(stored.size));
    };
    let file = app.files.open(&stored.place).await.map_err(|_| missing())?;
    let whole = download.state == State::Completed && range.is_none();
    let status = if whole {
        StatusCode::OK
    } else {
        StatusCode::PARTIAL_CONTENT
    };
    let sent = headers(&download.name, &part, whole, stored.size);
    Ok((status, AppendHeaders(sent), body(file, part)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_cannot_break_out_of_the_header() {
        assert_eq!(
            attachment("a \"b\";c\\d.txt"),
            "attachment; filename=\"a__b__c_d.txt\"; \
             filename*=UTF-8''a%20%22b%22%3Bc%5Cd.txt"
        );
    }
}
