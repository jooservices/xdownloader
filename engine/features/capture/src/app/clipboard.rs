//! Watches the clipboard when enabled by the capture policy and offers copied links once.
//!
//! Clipboard text is private: text that is not a single downloadable link is dropped immediately
//! and is never logged or persisted.
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::time::{MissedTickBehavior, interval};
use url::Url;
use xd_core::control::{Event, Events, Stop};
use xd_store_kit::{Pool, append};

pub use xd_platform_os::clipboard::Clipboard;

use crate::app::rules::RuleBook;
use crate::domain::link::well_formed;
use crate::domain::policy::{
    CapturePolicy, CaptureRule, Decision, POLICY_CHANGED_EVENT, Policy, decide_with,
    seen_from_capture,
};
use crate::store;

/// The module event emitted when a copied link is offered to the user.
pub const CLIPBOARD_EVENT: &str = "capture.clipboard";

/// How often the clipboard is polled while clipboard watching is enabled.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);

fn single_link(text: &str) -> Option<&str> {
    let trimmed = text.trim();
    if !well_formed(trimmed) {
        return None;
    }
    let parsed = Url::parse(trimmed).ok()?;
    let supported = matches!(parsed.scheme(), "http" | "https" | "ftp" | "sftp");
    let has_host = !parsed.host_str().unwrap_or_default().is_empty();
    (supported && has_host).then_some(trimmed)
}

fn has_extension(name: &str) -> bool {
    name.rfind('.')
        .is_some_and(|dot| dot > 0 && dot + 1 < name.len())
}

/// Decides whether clipboard `text` should be offered as a download link under `policy`,
/// returning the trimmed link when it differs from `last` and passes [`decide`].
#[must_use]
pub fn offer(text: &str, last: &str, policy: &Policy) -> Option<String> {
    offer_with(text, last, policy, &[])
}

/// [`offer`] under the signed site rules `signed` as well.
#[must_use]
pub fn offer_with(
    text: &str,
    last: &str,
    policy: &Policy,
    signed: &[CaptureRule],
) -> Option<String> {
    if !policy.clipboard {
        return None;
    }
    let link = single_link(text)?;
    if link == last {
        return None;
    }
    let seen = seen_from_capture(link, "GET", None, None, false);
    if !has_extension(&seen.name) {
        return None;
    }
    (decide_with(policy, signed, &seen) == Decision::Take).then(|| link.to_owned())
}

/// Builds the `capture.clipboard` module event carrying `link`.
#[must_use]
pub fn clipboard_event(link: &str) -> Event {
    Event::Module {
        name: CLIPBOARD_EVENT.to_owned(),
        version: 1,
        subject: String::new(),
        data: json!({ "link": link }),
    }
}

fn policy_from_event(event: &Event) -> Option<Policy> {
    let Event::Module { name, data, .. } = event else {
        return None;
    };
    if name != POLICY_CHANGED_EVENT {
        return None;
    }
    serde_json::from_value::<CapturePolicy>(data.clone())
        .ok()
        .map(CapturePolicy::into_policy)
}

async fn load_or_default(pool: &Pool) -> Policy {
    store::load_policy(pool)
        .await
        .map(CapturePolicy::into_policy)
        .unwrap_or_default()
}

async fn publish(pool: &Pool, events: &Events, event: Event) {
    let stored = event.clone();
    let _ = pool.write(move |tx| append(tx, &stored)).await;
    let _ = events.0.send(event);
}

async fn poll_once(
    pool: &Pool,
    clipboard: &dyn Clipboard,
    events: &Events,
    policy: &Policy,
    book: &RuleBook,
    last: &mut String,
) {
    if !policy.clipboard {
        return;
    }
    let Some(text) = clipboard.text().await else {
        return;
    };
    let offered = offer_with(&text, last, policy, &book.rules());
    drop(text);
    if let Some(link) = offered {
        let event = clipboard_event(&link);
        *last = link;
        publish(pool, events, event).await;
    }
}

async fn apply_event(pool: &Pool, received: Result<Event, RecvError>, policy: &mut Policy) {
    match received {
        Ok(event) => {
            if let Some(updated) = policy_from_event(&event) {
                *policy = updated;
            }
        }
        Err(_) => {
            *policy = load_or_default(pool).await;
        }
    }
}

/// Subscribes synchronously to `events` for policy updates and polls `clipboard` every second
/// while `policy.clipboard` is enabled, emitting `capture.clipboard` once per copied link until
/// `stop`.
pub fn watch(
    pool: Pool,
    clipboard: Arc<dyn Clipboard>,
    events: Events,
    stop: Stop,
) -> impl Future<Output = ()> + Send {
    watch_with(pool, clipboard, events, stop, Arc::new(RuleBook::empty()))
}

/// [`watch`] that reads the signed site rules of `book` at every decision.
pub fn watch_with(
    pool: Pool,
    clipboard: Arc<dyn Clipboard>,
    events: Events,
    mut stop: Stop,
    book: Arc<RuleBook>,
) -> impl Future<Output = ()> + Send {
    let mut rx = events.0.subscribe();
    async move {
        let mut policy = load_or_default(&pool).await;
        let mut last = String::new();
        let mut ticker = interval(POLL_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = stop.wait() => return,
                received = rx.recv() => apply_event(&pool, received, &mut policy).await,
                _ = ticker.tick() => {
                    poll_once(&pool, clipboard.as_ref(), &events, &policy, &book, &mut last).await;
                }
            }
        }
    }
}
