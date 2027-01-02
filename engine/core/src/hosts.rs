//! Per-host limits learned from refused connections.

use async_trait::async_trait;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_AGE_SECONDS: i64 = 30 * 24 * 60 * 60;

/// Stores learned connection limits for hosts.
#[async_trait]
pub trait HostLimits: Send + Sync {
    /// Returns a remembered limit, deleting it when it is more than 30 days old.
    async fn get(&self, host: &str) -> Option<u16>;

    /// Learns that opening `refused_at` connections was refused.
    async fn learn(&self, host: &str, refused_at: u16);
}

struct LearnedLimit {
    connections: u16,
    learned_at: i64,
}

/// An in-memory host limit store, also suitable when no persistent store is configured.
pub struct HostLimitsMemory {
    limits: Mutex<HashMap<String, LearnedLimit>>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl Default for HostLimitsMemory {
    fn default() -> Self {
        Self::with_clock(now_seconds)
    }
}

impl HostLimitsMemory {
    /// Creates a store that reads the current time from `clock`, in Unix seconds.
    pub fn with_clock(clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self {
            limits: Mutex::default(),
            clock: Arc::new(clock),
        }
    }
}

#[async_trait]
impl HostLimits for HostLimitsMemory {
    async fn get(&self, host: &str) -> Option<u16> {
        let now = (self.clock)();
        let mut limits = self.limits.lock().unwrap_or_else(PoisonError::into_inner);
        match limits.get(host) {
            Some(limit) if now.saturating_sub(limit.learned_at) > MAX_AGE_SECONDS => {
                limits.remove(host);
                None
            }
            Some(limit) => Some(limit.connections),
            None => None,
        }
    }

    async fn learn(&self, host: &str, refused_at: u16) {
        let now = (self.clock)();
        let learned = refused_at.saturating_sub(1).clamp(1, 32);
        let mut limits = self.limits.lock().unwrap_or_else(PoisonError::into_inner);
        limits
            .entry(host.to_owned())
            .and_modify(|limit| {
                limit.connections = limit.connections.min(learned);
                limit.learned_at = now;
            })
            .or_insert(LearnedLimit {
                connections: learned,
                learned_at: now,
            });
    }
}

fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    };

    #[tokio::test]
    async fn learning_a_refusal_at_one_keeps_the_minimum_limit() {
        let limits = HostLimitsMemory::default();
        limits.learn("a.com", 1).await;
        assert_eq!(limits.get("a.com").await, Some(1));
    }

    #[tokio::test]
    async fn repeated_refusals_only_lower_the_remembered_limit() {
        let limits = HostLimitsMemory::default();
        limits.learn("a.com", 9).await;
        limits.learn("a.com", 12).await;
        assert_eq!(limits.get("a.com").await, Some(8));
        limits.learn("a.com", 5).await;
        assert_eq!(limits.get("a.com").await, Some(4));
        limits.learn("max.com", 99).await;
        assert_eq!(limits.get("max.com").await, Some(32));
    }

    #[tokio::test]
    async fn limits_expire_only_after_thirty_days_and_expired_rows_stay_deleted() {
        let now = Arc::new(AtomicI64::new(1_000));
        let clock = Arc::clone(&now);
        let limits = HostLimitsMemory::with_clock(move || clock.load(Ordering::SeqCst));
        limits.learn("recent.com", 9).await;
        limits.learn("expired.com", 9).await;

        now.store(1_000 + 30 * 24 * 60 * 60, Ordering::SeqCst);
        assert_eq!(limits.get("recent.com").await, Some(8));
        now.store(1_000 + 31 * 24 * 60 * 60, Ordering::SeqCst);
        assert_eq!(limits.get("expired.com").await, None);
        now.store(1_000, Ordering::SeqCst);
        assert_eq!(limits.get("expired.com").await, None);
    }

    #[tokio::test]
    async fn an_unknown_host_has_no_remembered_limit() {
        let limits = HostLimitsMemory::default();
        assert_eq!(limits.get("unknown.com").await, None);
    }
}
