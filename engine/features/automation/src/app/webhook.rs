//! What a signed webhook sends: the body, the signature and the times of the tries.

use hmac::{Hmac, KeyInit, Mac};
use serde_json::json;
use sha2::Sha256;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use xd_core::control::{Event, Secret};

/// The names of the events that are not a fact of a module.
const BASIC: [&str; 4] = ["completed", "failed", "changed", "removed"];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The hexadecimal HMAC-SHA256 of `data`, with `key`.
#[must_use]
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts keys of any length");
    mac.update(data);
    hex(&mac.finalize().into_bytes())
}

/// The hexadecimal HMAC-SHA256 of `<at>.<body>`, with the secret as the key.
#[must_use]
pub fn signature(secret: &Secret, at: i64, body: &[u8]) -> String {
    let mut message = format!("{at}.").into_bytes();
    message.extend_from_slice(body);
    hmac_sha256(secret.0.as_bytes(), &message)
}

/// The time as text: `2026-12-23T07:30:00Z`.
fn rfc3339(seconds: i64) -> String {
    OffsetDateTime::from_unix_timestamp(seconds)
        .ok()
        .and_then(|time| time.format(&Rfc3339).ok())
        .unwrap_or_default()
}

/// The body `{ "id", "at", "event" }` of the event with this number, made at `at_millis`.
#[must_use]
pub fn payload(id: i64, at_millis: i64, event: &Event) -> Vec<u8> {
    let at = rfc3339(at_millis.div_euclid(1000));
    json!({ "id": id, "at": at, "event": event })
        .to_string()
        .into_bytes()
}

/// The name that a webhook lists to get this event: `completed`, `failed`, `changed`, `removed`
/// or the name of the module event.
#[must_use]
pub fn event_name(event: &Event) -> &str {
    match event {
        Event::Completed { .. } => "completed",
        Event::Failed { .. } => "failed",
        Event::Changed { .. } => "changed",
        Event::Removed { .. } => "removed",
        Event::Module { name, .. } => name,
    }
}

/// Is this a name that can be listed: one of the four, or a name of a module event with its
/// module first (`schedule.started`)?
#[must_use]
pub fn is_event_name(name: &str) -> bool {
    BASIC.contains(&name)
        || name
            .split_once('.')
            .is_some_and(|(module, rest)| !module.is_empty() && !rest.is_empty())
}

/// Seconds until the next try after `tries` tries have failed; `None` after the last one.
#[must_use]
pub fn wait_after(tries: u32) -> Option<i64> {
    match tries {
        1 => Some(10),
        2 => Some(60),
        3 => Some(5 * 60),
        4 => Some(30 * 60),
        5 => Some(2 * 60 * 60),
        6 => Some(6 * 60 * 60),
        7 => Some(24 * 60 * 60),
        _ => None,
    }
}
