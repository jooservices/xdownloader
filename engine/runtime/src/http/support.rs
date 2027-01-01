//! What the routes need besides the API kit: the body of a request as JSON, and the data that a
//! probe keeps for a while.
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use axum::http::HeaderMap;
use axum::response::Response;
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use tokio::time::Instant;
use xd_api_kit::{ApiState, Problem, once, scope};

use super::problem::invalid;
use super::{OWNER, PREFIX};

/// A draft is remembered for ten minutes.
pub(super) const DRAFT_LIFE: Duration = Duration::from_secs(10 * 60);

/// A read import is remembered for one hour.
pub(super) const IMPORT_LIFE: Duration = Duration::from_secs(60 * 60);

/// The body of a request as JSON. What is damaged, unknown or of the wrong type is `link.invalid`:
/// the error catalogue has no code for a damaged body.
pub(super) fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Problem> {
    serde_json::from_slice(body).map_err(|_| invalid())
}

/// Runs `run` once for the `Idempotency-Key` of the request; without a key it runs every time. The
/// same key with another body is 422 `idempotency.mismatch`.
pub(super) async fn keyed(
    api: &ApiState,
    headers: &HeaderMap,
    path: &str,
    body: &[u8],
    run: impl AsyncFnOnce() -> Response,
) -> Response {
    let key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok());
    match key {
        Some(key) => {
            let scope = scope(OWNER, "POST", &format!("{PREFIX}{path}"));
            once(&api.pool, &scope, key, Sha256::digest(body).into(), run).await
        }
        None => run().await,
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
