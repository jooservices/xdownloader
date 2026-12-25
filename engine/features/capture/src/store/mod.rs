//! The table `capture_item`.
use rusqlite::{OptionalExtension, params};
use xd_store_kit::{Migration, Pool, StoreError};

use crate::domain::capture::{Capture, State};

/// The name of the module and the prefix of its tables.
pub const MODULE: &str = "capture";

pub(crate) const MIGRATIONS: [Migration; 1] = [Migration {
    module: MODULE,
    version: 1,
    sql: "CREATE TABLE capture_item(id TEXT PRIMARY KEY, key TEXT, state TEXT, \
          download_id TEXT, reason TEXT, at INTEGER); \
          CREATE INDEX capture_item_key ON capture_item(key, at)",
}];

/// What the table says about a key.
pub(crate) enum Claim {
    /// Nobody asked within the window: the row is new.
    Fresh,
    /// The same click is known.
    Again(Capture),
}

fn row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, String, Option<String>, Option<String>)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

fn capture(found: (String, String, Option<String>, Option<String>)) -> Result<Capture, StoreError> {
    let (id, state, download_id, reason) = found;
    let state = State::of(&state)
        .ok_or_else(|| StoreError::Damaged(format!("capture_item has the state {state}")))?;
    Ok(Capture {
        id,
        state,
        download_id,
        reason,
    })
}

const COLUMNS: &str = "id, state, download_id, reason";

/// The click that has this key and is not older than `since`, or a new row with `id`. Looking and
/// writing are one transaction, so two clicks at once make one row.
pub(crate) async fn claim(
    pool: &Pool,
    key: &str,
    id: &str,
    now: i64,
    since: i64,
) -> Result<Claim, StoreError> {
    let (key, id) = (key.to_owned(), id.to_owned());
    pool.write(move |tx| {
        let known = tx
            .query_row(
                &format!("SELECT {COLUMNS} FROM capture_item WHERE key = ?1 AND at > ?2 ORDER BY at DESC LIMIT 1"),
                params![key, since],
                row,
            )
            .optional()?;
        if let Some(known) = known {
            return capture(known).map(Claim::Again);
        }
        tx.execute(
            "INSERT INTO capture_item(id, key, state, download_id, reason, at) \
             VALUES (?1, ?2, 'waiting', NULL, NULL, ?3)",
            params![id, key, now],
        )?;
        Ok(Claim::Fresh)
    })
    .await
}

/// The capture with this id.
pub(crate) async fn find(pool: &Pool, id: &str) -> Result<Option<Capture>, StoreError> {
    let id = id.to_owned();
    pool.read(move |db| {
        db.query_row(
            &format!("SELECT {COLUMNS} FROM capture_item WHERE id = ?1"),
            params![id],
            row,
        )
        .optional()?
        .map(capture)
        .transpose()
    })
    .await
}

/// Writes the answer of a capture.
pub(crate) async fn save(pool: &Pool, now: &Capture) -> Result<(), StoreError> {
    let (id, state, download, reason) = (
        now.id.clone(),
        now.state.name(),
        now.download_id.clone(),
        now.reason.clone(),
    );
    pool.write(move |tx| {
        tx.execute(
            "UPDATE capture_item SET state = ?2, download_id = ?3, reason = ?4 WHERE id = ?1",
            params![id, state, download, reason],
        )?;
        Ok(())
    })
    .await
}

/// Forgets a capture.
pub(crate) async fn remove(pool: &Pool, id: &str) -> Result<(), StoreError> {
    let id = id.to_owned();
    pool.write(move |tx| {
        tx.execute("DELETE FROM capture_item WHERE id = ?1", params![id])?;
        Ok(())
    })
    .await
}
