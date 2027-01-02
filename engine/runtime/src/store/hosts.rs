//! SQLite implementation of the core's remembered host connection limits.

use async_trait::async_trait;
use rusqlite::{OptionalExtension, params};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use xd_core::hosts::HostLimits;
use xd_store_kit::Pool;

const MAX_AGE_SECONDS: i64 = 30 * 24 * 60 * 60;

/// Host limits stored in the engine database.
pub struct SqliteHostLimits {
    pool: Pool,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
}

impl SqliteHostLimits {
    /// Uses the engine database and the system clock.
    pub fn new(pool: Pool) -> Self {
        Self::with_clock(pool, now_seconds)
    }

    /// Uses the engine database and `clock`, in Unix seconds.
    pub fn with_clock(pool: Pool, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        Self {
            pool,
            clock: Arc::new(clock),
        }
    }
}

#[async_trait]
impl HostLimits for SqliteHostLimits {
    async fn get(&self, host: &str) -> Option<u16> {
        let (host, query_host) = (host.to_owned(), host.to_owned());
        let now = (self.clock)();
        let row = self
            .pool
            .read(move |db| {
                db.query_row(
                    "SELECT connections, learned_at FROM core_host_limit WHERE host = ?1",
                    params![query_host],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
                )
                .optional()
                .map_err(Into::into)
            })
            .await
            .ok()
            .flatten();
        let (connections, learned_at) = row?;
        if learned_at.is_some_and(|at| now.saturating_sub(at) > MAX_AGE_SECONDS) {
            self.delete(host).await;
            return None;
        }
        u16::try_from(connections).ok()
    }

    async fn learn(&self, host: &str, refused_at: u16) {
        let (host, now) = (host.to_owned(), (self.clock)());
        let connections = refused_at.saturating_sub(1).clamp(1, 32);
        let _ = self
            .pool
            .write(move |db| {
                db.execute(
                    "INSERT INTO core_host_limit(host, connections, learned_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT(host) DO UPDATE SET \
                     connections = MIN(COALESCE(core_host_limit.connections, excluded.connections), excluded.connections), \
                     learned_at = excluded.learned_at",
                    params![host, connections, now],
                )?;
                Ok(())
            })
            .await;
    }
}

impl SqliteHostLimits {
    async fn delete(&self, host: String) {
        let _ = self
            .pool
            .write(move |db| {
                db.execute("DELETE FROM core_host_limit WHERE host = ?1", params![host])?;
                Ok(())
            })
            .await;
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
    use std::sync::atomic::{AtomicI64, Ordering};

    async fn host_limits() -> (tempfile::TempDir, SqliteHostLimits) {
        let directory = tempfile::tempdir().unwrap();
        let pool = xd_store_kit::open(&directory.path().join("engine.db"))
            .await
            .unwrap();
        crate::store::SqliteDownloads::open(pool.clone())
            .await
            .unwrap();
        (directory, SqliteHostLimits::new(pool))
    }

    #[tokio::test]
    async fn sqlite_limits_only_lower_and_keep_the_one_to_thirty_two_bounds() {
        let (_directory, limits) = host_limits().await;
        limits.learn("a.com", 9).await;
        limits.learn("a.com", 12).await;
        assert_eq!(limits.get("a.com").await, Some(8));
        limits.learn("a.com", 5).await;
        assert_eq!(limits.get("a.com").await, Some(4));
        limits.learn("min.com", 1).await;
        limits.learn("max.com", 99).await;
        assert_eq!(limits.get("min.com").await, Some(1));
        assert_eq!(limits.get("max.com").await, Some(32));
    }

    #[tokio::test]
    async fn sqlite_limits_return_none_for_an_unknown_host() {
        let (_directory, limits) = host_limits().await;
        assert_eq!(limits.get("unknown.com").await, None);
    }

    #[tokio::test]
    async fn learned_limits_expire_and_are_deleted_at_thirty_one_days_ac3() {
        let directory = tempfile::tempdir().unwrap();
        let pool = xd_store_kit::open(&directory.path().join("engine.db"))
            .await
            .unwrap();
        crate::store::SqliteDownloads::open(pool.clone())
            .await
            .unwrap();
        let now = Arc::new(AtomicI64::new(1_000));
        let clock = Arc::clone(&now);
        let limits =
            SqliteHostLimits::with_clock(pool.clone(), move || clock.load(Ordering::SeqCst));
        limits.learn("recent.com", 9).await;
        limits.learn("expired.com", 9).await;

        now.store(1_000 + 29 * 24 * 60 * 60, Ordering::SeqCst);
        assert_eq!(limits.get("recent.com").await, Some(8));
        now.store(1_000 + 31 * 24 * 60 * 60, Ordering::SeqCst);
        assert_eq!(limits.get("expired.com").await, None);
        let count = pool
            .read(|db| {
                db.query_row(
                    "SELECT COUNT(*) FROM core_host_limit WHERE host = 'expired.com'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(Into::into)
            })
            .await
            .unwrap();
        assert_eq!(count, 0);
    }
}
