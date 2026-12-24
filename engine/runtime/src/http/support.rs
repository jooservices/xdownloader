//! What every route of the API needs: the ETag, the revision a client read, one answer for one key,
//! and the data that a probe keeps for a while.
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use axum::http::{HeaderMap, header};
use serde::de::DeserializeOwned;
use tokio::time::Instant;
use xd_core::control::ControlError;

use super::problem::ApiError;

/// A key is remembered for a day.
const KEY_LIFE: Duration = Duration::from_secs(24 * 3600);
/// A draft is remembered for ten minutes.
pub(super) const DRAFT_LIFE: Duration = Duration::from_secs(10 * 60);

/// The body of a request as JSON. What is damaged, unknown or of the wrong type is `link.invalid`:
/// the error catalogue has no code for a damaged body.
pub(super) fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|_| ApiError::invalid())
}

/// The ETag of a revision.
pub(super) fn etag(revision: u64) -> String {
    format!("\"{revision}\"")
}

/// The revision the client read: `None` without the header, an error when the header is not a
/// revision that ever existed (`"3"`, `W/"3"` and `3` are read, everything else never matches).
pub(super) fn if_match(headers: &HeaderMap) -> Result<Option<u64>, ApiError> {
    let Some(value) = headers.get(header::IF_MATCH) else {
        return Ok(None);
    };
    value
        .to_str()
        .ok()
        .map(|text| text.trim().trim_start_matches("W/").trim_matches('"'))
        .and_then(|text| text.parse().ok())
        .map(Some)
        .ok_or_else(ApiError::revision_old)
}

/// The answer to a key, so that one click makes one object.
#[derive(Default)]
pub(super) struct Once {
    seen: tokio::sync::Mutex<HashMap<String, (String, Instant)>>,
}

impl Once {
    /// Runs `add` unless the key made an object before; then that object is the answer. Without a
    /// key `add` always runs.
    pub(super) async fn run(
        &self,
        key: Option<&str>,
        add: impl Future<Output = Result<String, ControlError>>,
    ) -> Result<String, ControlError> {
        let Some(key) = key else {
            return add.await;
        };
        let mut seen = self.seen.lock().await;
        seen.retain(|_, (_, at)| at.elapsed() < KEY_LIFE);
        if let Some((id, _)) = seen.get(key) {
            return Ok(id.clone());
        }
        let id = add.await?;
        seen.insert(key.to_owned(), (id.clone(), Instant::now()));
        Ok(id)
    }
}

/// Things that are forgotten after a time.
pub(super) struct Kept<T> {
    life: Duration,
    all: Mutex<HashMap<String, (T, Instant)>>,
}

impl<T: Clone> Kept<T> {
    pub(super) fn new(life: Duration) -> Self {
        Self {
            life,
            all: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn put(&self, id: String, value: T) {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.retain(|_, (_, at)| at.elapsed() < self.life);
        all.insert(id, (value, Instant::now()));
    }

    pub(super) fn get(&self, id: &str) -> Option<T> {
        let all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.get(id)
            .filter(|(_, at)| at.elapsed() < self.life)
            .map(|(value, _)| value.clone())
    }

    pub(super) fn take(&self, id: &str) -> Option<T> {
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.remove(id).map(|(value, _)| value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_revision_is_written_with_quotes() {
        assert_eq!(etag(12), "\"12\"");
    }

    #[test]
    fn a_poisoned_lock_does_not_lose_the_drafts() {
        let kept = std::sync::Arc::new(Kept::new(DRAFT_LIFE));
        let other = kept.clone();
        let _ = std::thread::spawn(move || {
            let _guard = other.all.lock().unwrap();
            panic!("poison");
        })
        .join();
        kept.put("a".into(), 1);
        assert_eq!(kept.get("a"), Some(1));
        assert_eq!(kept.take("a"), Some(1));
        assert_eq!(kept.take("a"), None);
    }
}
