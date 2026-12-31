//! Recognises the page that asks "are you human?". We only recognise it; a person answers it.
use hyper::HeaderMap;
use serde_json::json;
use xd_core::control::{Event, Failure};

use crate::domain::fallback::{REFUSED, Try};

/// The hold code of a download that waits for a person to pass the check.
pub const HUMAN_CHECK: &str = "source.human_check";

/// The module event published when a download is held for a human check.
pub const EVENT: &str = "capture.human_check";

/// The error code of a server that is too busy, also the answer of a check page with status 503.
pub const BUSY: &str = "source.busy";

/// Pages that load one of these belong to a check.
const MARKERS: [&[u8]; 3] = [
    b"challenges.cloudflare.com",
    b"hcaptcha.com",
    b"google.com/recaptcha",
];

fn mitigated(headers: &HeaderMap) -> bool {
    headers
        .get("cf-mitigated")
        .is_some_and(|value| value.as_bytes().eq_ignore_ascii_case(b"challenge"))
}

fn loads_check(first: &[u8]) -> bool {
    MARKERS.iter().any(|marker| {
        first
            .windows(marker.len())
            .any(|part| part.eq_ignore_ascii_case(marker))
    })
}

/// True for 403 or 503 with `cf-mitigated: challenge`, or for a page that loads
/// `challenges.cloudflare.com`, `hcaptcha.com` or `google.com/recaptcha` in its `first` bytes.
#[must_use]
pub fn is_challenge(status: u16, headers: &HeaderMap, first: &[u8]) -> bool {
    (matches!(status, 403 | 503) && mitigated(headers)) || loads_check(first)
}

/// Whether the answer of the server must be looked at, after the last way of the engine failed.
///
/// A refusal is looked at only when every way is used up (`next` is the browser); a busy server
/// is looked at at once, because nothing else follows.
#[must_use]
pub fn look_wanted(failure: &Failure, next: Option<Try>) -> bool {
    match failure.code.as_str() {
        REFUSED => next == Some(Try::Browser),
        BUSY => true,
        _ => false,
    }
}

/// Builds the `capture.human_check` module event for `capture_id` and the held `download_id`.
#[must_use]
pub fn held_event(capture_id: &str, download_id: &str) -> Event {
    Event::Module {
        name: EVENT.to_owned(),
        version: 1,
        subject: capture_id.to_owned(),
        data: json!({ "download_id": download_id }),
    }
}
