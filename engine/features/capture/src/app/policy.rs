//! Use cases for capture policy persistence, live updates, and the in-memory missed log.
use std::collections::VecDeque;
use std::sync::Mutex;

use serde::Deserialize;
use utoipa::ToSchema;
use xd_core::control::Events;
use xd_store_kit::{Pool, StoreError};

use crate::domain::policy::{
    BypassKey, CaptureMiss, CapturePolicy, CaptureRule, Policy, Reason, format_timestamp,
    parse_timestamp, validate_policy,
};
use crate::store::{self, PolicyWrite};

/// Maximum number of missed captures kept in memory.
pub const MAX_MISSED: usize = 100;

/// Default lookback window in minutes for `GET /captures/missed`.
pub const DEFAULT_MINUTES: i64 = 10;

const MS_PER_MINUTE: i64 = 60_000;

struct StoredMiss {
    miss: CaptureMiss,
    at_ms: i64,
}

/// In-memory ring buffer of the last [`MAX_MISSED`] missed captures, newest first.
///
/// Only the fields of [`CaptureMiss`] are stored; no headers or cookies are ever retained.
#[derive(Default)]
pub struct MissedStore {
    entries: Mutex<VecDeque<StoredMiss>>,
}

impl MissedStore {
    /// Creates an empty missed-capture store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a [`CaptureMiss`] reported by the extension, using its timestamp or `fallback_ms`.
    pub fn record(&self, miss: CaptureMiss, fallback_ms: i64) {
        let at_ms = parse_timestamp(&miss.at).unwrap_or(fallback_ms);
        self.push(StoredMiss { miss, at_ms });
    }

    /// Records an engine refusal (`403 capture.refused`) directly into the missed store.
    pub fn record_refused(
        &self,
        link: &str,
        page: &str,
        name: &str,
        site: &str,
        reason: Reason,
        at_ms: i64,
    ) {
        let miss = CaptureMiss {
            at: format_timestamp(at_ms),
            link: link.to_owned(),
            page: page.to_owned(),
            name: name.to_owned(),
            site: site.to_owned(),
            reason,
        };
        self.push(StoredMiss { miss, at_ms });
    }

    fn push(&self, entry: StoredMiss) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard.push_front(entry);
        while guard.len() > MAX_MISSED {
            guard.pop_back();
        }
    }

    /// Lists recorded misses within the last `minutes` (default [`DEFAULT_MINUTES`]), newest first.
    #[must_use]
    pub fn list(&self, now_ms: i64, minutes: Option<i64>) -> Vec<CaptureMiss> {
        let window = minutes.unwrap_or(DEFAULT_MINUTES);
        if window <= 0 {
            return Vec::new();
        }
        let cutoff = now_ms.saturating_sub(window.saturating_mul(MS_PER_MINUTE));
        let guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .iter()
            .filter(|entry| entry.at_ms >= cutoff)
            .map(|entry| entry.miss.clone())
            .collect()
    }
}

/// Partial update body for `PATCH /capture-policy`.
#[derive(Clone, Debug, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PolicyPatch {
    /// Master switch for browser download capture.
    #[schema(nullable = false)]
    pub enabled: Option<bool>,
    /// Allowed file extensions or MIME types/wildcards.
    #[schema(nullable = false)]
    pub types: Option<Vec<String>>,
    /// Minimum file size in bytes.
    #[schema(nullable = false)]
    pub min_bytes: Option<u64>,
    /// Hosts that are never captured.
    #[schema(nullable = false)]
    pub skip_sites: Option<Vec<String>>,
    /// Hosts where the offer button is hidden.
    #[schema(nullable = false)]
    pub hidden_button_sites: Option<Vec<String>>,
    /// Modifier key that skips capture for one click.
    #[schema(nullable = false)]
    pub bypass_key: Option<BypassKey>,
    /// Whether private windows may be captured.
    #[schema(nullable = false)]
    pub private_windows: Option<bool>,
    /// Whether inline files (PDF, audio, video) are captured.
    #[schema(nullable = false)]
    pub take_inline: Option<bool>,
    /// Whether clipboard watching is enabled.
    #[schema(nullable = false)]
    pub clipboard: Option<bool>,
    /// Whether signed site rules update automatically.
    #[schema(nullable = false)]
    pub update_rules: Option<bool>,
    /// Per-site overrides.
    #[schema(nullable = false)]
    pub site_rules: Option<Vec<CaptureRule>>,
    /// Optional echoed revision field (ignored; `If-Match` controls concurrency).
    #[schema(nullable = false)]
    pub revision: Option<u64>,
}

impl PolicyPatch {
    fn apply(mut self, mut policy: Policy) -> Result<Policy, &'static str> {
        if let Some(enabled) = self.enabled.take() {
            policy.enabled = enabled;
        }
        if let Some(types) = self.types.take() {
            policy.types = types;
        }
        if let Some(min_bytes) = self.min_bytes.take() {
            policy.min_bytes = min_bytes;
        }
        if let Some(skip_sites) = self.skip_sites.take() {
            policy.skip_sites = skip_sites;
        }
        if let Some(hidden_button_sites) = self.hidden_button_sites.take() {
            policy.hidden_button_sites = hidden_button_sites;
        }
        if let Some(bypass_key) = self.bypass_key.take() {
            policy.bypass_key = bypass_key;
        }
        self.apply_flags(&mut policy);
        validate_policy(&policy)?;
        Ok(policy)
    }

    fn apply_flags(self, policy: &mut Policy) {
        if let Some(private_windows) = self.private_windows {
            policy.private_windows = private_windows;
        }
        if let Some(take_inline) = self.take_inline {
            policy.take_inline = take_inline;
        }
        if let Some(clipboard) = self.clipboard {
            policy.clipboard = clipboard;
        }
        if let Some(update_rules) = self.update_rules {
            policy.update_rules = update_rules;
        }
        if let Some(site_rules) = self.site_rules {
            policy.site_rules = site_rules;
        }
    }
}

/// Errors returned when updating the capture policy.
#[derive(Debug)]
pub enum PolicyError {
    /// `If-Match` revision did not match the stored revision (`412 revision.old`).
    RevisionOld,
    /// A field value failed validation (`422 setting.invalid {field}`).
    Invalid(&'static str),
    /// Store error.
    Store(StoreError),
}

impl From<StoreError> for PolicyError {
    fn from(error: StoreError) -> Self {
        Self::Store(error)
    }
}

/// Reads the current capture policy and revision.
///
/// # Errors
/// The error of the store.
pub async fn current(pool: &Pool) -> Result<CapturePolicy, StoreError> {
    store::load_policy(pool).await
}

/// Applies `patch` if the stored revision equals `expected`, persists it, and broadcasts
/// `capture.policy_changed` so every connected browser updates immediately.
///
/// # Errors
/// [`PolicyError::RevisionOld`], [`PolicyError::Invalid`], or [`PolicyError::Store`].
pub async fn update(
    pool: &Pool,
    events: &Events,
    expected: u64,
    patch: PolicyPatch,
) -> Result<CapturePolicy, PolicyError> {
    match store::save_policy(pool, expected, move |policy| patch.apply(policy)).await? {
        PolicyWrite::Saved(shown, event) => {
            let _ = events.0.send(event);
            Ok(shown)
        }
        PolicyWrite::Conflict => Err(PolicyError::RevisionOld),
        PolicyWrite::Invalid(field) => Err(PolicyError::Invalid(field)),
    }
}
