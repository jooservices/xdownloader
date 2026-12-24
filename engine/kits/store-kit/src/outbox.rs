//! The outbox: events are written in the transaction of the change and delivered afterwards.
//!
//! A listener keeps the number of the last event it handled. After a crash it starts from that
//! number, so no event is lost and a handled one is not sent again.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{OptionalExtension, params};
use tokio::sync::watch;
use xd_core::control::{Event, Stop};

use crate::{Migration, Pool, StoreError, Tx, migrate};

const CREATE_TABLES: &str = "CREATE TABLE kit_event(id INTEGER PRIMARY KEY AUTOINCREMENT, \
    at INTEGER NOT NULL, json TEXT NOT NULL); \
    CREATE TABLE kit_cursor(listener TEXT PRIMARY KEY, last_id INTEGER NOT NULL);";
const MIGRATIONS: [Migration; 1] = [Migration {
    module: "kit",
    version: 1,
    sql: CREATE_TABLES,
}];
const KEEP_MILLIS: i64 = 30 * 24 * 60 * 60 * 1000;
const LONGEST_PAUSE_SECONDS: u64 = 60;

/// An event as stored: its number, its time and the event itself.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredEvent {
    pub id: i64,
    /// Unix time in milliseconds.
    pub at: i64,
    pub event: Event,
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Create the tables of the outbox when missing and delete events older than 30 days.
/// Call it once when the engine starts, before any [`append`] or [`listen`].
///
/// # Errors
/// The error of the store.
pub async fn prepare(pool: &Pool) -> Result<(), StoreError> {
    migrate(pool, "kit", &MIGRATIONS).await?;
    let oldest = now_millis() - KEEP_MILLIS;
    pool.write(move |tx| {
        tx.execute("DELETE FROM kit_event WHERE at < ?1", params![oldest])?;
        Ok(())
    })
    .await
}

/// Write `event` in the transaction of the caller and return its number. The listeners are woken
/// when the caller commits; when it rolls back, the event never existed.
///
/// # Errors
/// [`StoreError::Sql`] when the event cannot be written.
pub fn append(tx: &Tx<'_>, event: &Event) -> Result<i64, StoreError> {
    let json = serde_json::to_string(event).map_err(|e| StoreError::Sql(e.to_string()))?;
    tx.execute(
        "INSERT INTO kit_event(at, json) VALUES (?1, ?2)",
        params![now_millis(), json],
    )?;
    tx.appended.set(true);
    Ok(tx.last_insert_rowid())
}

fn decode(id: i64, at: i64, json: &str) -> Result<StoredEvent, StoreError> {
    let event = serde_json::from_str(json).map_err(|e| StoreError::Sql(e.to_string()))?;
    Ok(StoredEvent { id, at, event })
}

/// Every stored event, oldest first.
///
/// # Errors
/// [`StoreError::Sql`] when the outbox is not prepared or an event cannot be read.
pub async fn stored_events(pool: &Pool) -> Result<Vec<StoredEvent>, StoreError> {
    pool.read(|c| {
        let mut statement = c.prepare("SELECT id, at, json FROM kit_event ORDER BY id")?;
        let rows =
            statement.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?;
        rows.map(|row| {
            let (id, at, json) = row?;
            decode(id, at, &json)
        })
        .collect()
    })
    .await
}

async fn next_event(
    pool: &Pool,
    listener: &'static str,
) -> Result<Option<StoredEvent>, StoreError> {
    pool.read(move |c| {
        let row = c
            .query_row(
                "SELECT id, at, json FROM kit_event WHERE id > \
                 COALESCE((SELECT last_id FROM kit_cursor WHERE listener = ?1), 0) \
                 ORDER BY id LIMIT 1",
                params![listener],
                |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)),
            )
            .optional()?;
        row.map(|(id, at, json)| decode(id, at, &json)).transpose()
    })
    .await
}

async fn save_cursor(pool: &Pool, listener: &'static str, last_id: i64) -> Result<(), StoreError> {
    pool.write(move |tx| {
        tx.execute(
            "INSERT INTO kit_cursor(listener, last_id) VALUES (?1, ?2) \
             ON CONFLICT(listener) DO UPDATE SET last_id = excluded.last_id",
            params![listener, last_id],
        )?;
        Ok(())
    })
    .await
}

/// 1, 2, 4 ... seconds, at most 60, for the n-th failure in a row (n starts at 1).
fn backoff(failures: u32) -> Duration {
    let seconds = 1_u64
        .checked_shl(failures.saturating_sub(1))
        .unwrap_or(u64::MAX);
    Duration::from_secs(seconds.min(LONGEST_PAUSE_SECONDS))
}

/// Deliver the events after the last handled one to `handle`, one by one, until `stop`.
///
/// The number is stored after `handle` has succeeded. When `handle` or the store fails, the same
/// event is tried again after 1, 2, 4 ... at most 60 seconds, and the following events wait.
pub async fn listen<F>(pool: Pool, listener: &'static str, handle: F, mut stop: Stop)
where
    F: AsyncFn(StoredEvent) -> Result<(), StoreError>,
{
    let mut wake = pool.wake.subscribe();
    let mut failures = 0_u32;
    while !*stop.0.borrow() {
        match step(&pool, listener, &handle).await {
            Ok(true) => failures = 0,
            Ok(false) => {
                failures = 0;
                idle(&mut wake, &mut stop).await;
            }
            Err(_) => {
                failures = failures.saturating_add(1);
                tokio::select! {
                    () = tokio::time::sleep(backoff(failures)) => {}
                    () = stop.wait() => {}
                }
            }
        }
    }
}

/// Handle the next event. `true` when there was one.
async fn step<F>(pool: &Pool, listener: &'static str, handle: &F) -> Result<bool, StoreError>
where
    F: AsyncFn(StoredEvent) -> Result<(), StoreError>,
{
    match next_event(pool, listener).await? {
        None => Ok(false),
        Some(stored) => {
            let id = stored.id;
            handle(stored).await?;
            save_cursor(pool, listener, id).await?;
            Ok(true)
        }
    }
}

async fn idle(wake: &mut watch::Receiver<u64>, stop: &mut Stop) {
    tokio::select! {
        _ = wake.changed() => {}
        () = stop.wait() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pause_doubles_up_to_sixty_seconds() {
        let seconds: Vec<u64> = [1, 2, 3, 4, 5, 6, 7, 8, 100, u32::MAX]
            .into_iter()
            .map(|n| backoff(n).as_secs())
            .collect();
        assert_eq!(seconds, [1, 2, 4, 8, 16, 32, 60, 60, 60, 60]);
    }

    #[test]
    fn a_failure_count_of_zero_waits_one_second() {
        assert_eq!(backoff(0), Duration::from_secs(1));
    }
}
