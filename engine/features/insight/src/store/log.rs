//! The table `insight_log`: the diary of each download.
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Row, params};
use xd_store_kit::{Migration, Pool, StoreError};
use xd_tool_kit::hide;

/// The most entries kept per download.
pub const LIMIT: usize = 1000;
const KEEP: i64 = 1000;
/// Equal entries closer than this many milliseconds are one entry with a count.
const MERGE_WITHIN: i64 = 10_000;
/// Entries in one answer.
const PAGE: usize = 100;
const ASK: i64 = 101;

/// The migration that creates the table.
pub(crate) const MIGRATION: Migration = Migration {
    module: crate::MODULE,
    version: 1,
    sql: "CREATE TABLE insight_log(id INTEGER PRIMARY KEY, download_id TEXT, at INTEGER, code TEXT, values_json TEXT, count INTEGER);\
          CREATE INDEX insight_log_download ON insight_log(download_id, id)",
};

/// One line of the diary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Unix time in milliseconds of the last time it happened.
    pub at: i64,
    /// How many equal entries came within 10 seconds.
    pub count: i64,
    /// What happened, as a code.
    pub code: String,
    /// Values of the code; links are hidden.
    pub values: BTreeMap<String, String>,
}

/// One page of the diary, oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page {
    /// The entries.
    pub items: Vec<Entry>,
    /// The cursor of the next page, `None` at the end.
    pub next: Option<String>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

fn damaged(error: &impl ToString) -> StoreError {
    StoreError::Damaged(error.to_string())
}

/// Writes one entry of the diary of `download`. Links in `values` are hidden.
///
/// # Errors
/// The error of the store.
pub async fn note(
    pool: &Pool,
    download: &str,
    code: &str,
    values: &[(&str, String)],
) -> Result<(), StoreError> {
    note_at(pool, download, code, values, now()).await
}

fn hidden_json(values: &[(&str, String)]) -> String {
    let hidden: BTreeMap<&str, String> = values.iter().map(|(k, v)| (*k, hide::text(v))).collect();
    serde_json::json!(hidden).to_string()
}

/// Writes one entry of the diary inside an open transaction. Links in `values` are hidden.
///
/// # Errors
/// The error of the store.
pub fn note_in(
    tx: &Connection,
    download: &str,
    code: &str,
    values: &[(&str, String)],
) -> Result<(), StoreError> {
    let json = hidden_json(values);
    write(tx, download, (code, &json), now())
}

/// Like [`note`] with the time of the entry in milliseconds.
///
/// # Errors
/// The error of the store.
pub async fn note_at(
    pool: &Pool,
    download: &str,
    code: &str,
    values: &[(&str, String)],
    at: i64,
) -> Result<(), StoreError> {
    let json = hidden_json(values);
    let (download, code) = (download.to_owned(), code.to_owned());
    pool.write(move |tx| write(tx, &download, (&code, &json), at))
        .await
}

/// Merges into the last entry when it is equal and recent; otherwise adds and trims.
fn write(
    tx: &Connection,
    download: &str,
    (code, json): (&str, &str),
    at: i64,
) -> Result<(), StoreError> {
    let last: Option<(i64, i64, String, String)> = tx
        .query_row(
            "SELECT id, at, code, values_json FROM insight_log WHERE download_id = ?1 \
             ORDER BY id DESC LIMIT 1",
            params![download],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    if let Some((id, then, last_code, last_json)) = last
        && last_code == code
        && last_json == json
        && at.saturating_sub(then) <= MERGE_WITHIN
    {
        tx.execute(
            "UPDATE insight_log SET count = count + 1, at = ?1 WHERE id = ?2",
            params![at, id],
        )?;
        return Ok(());
    }
    tx.execute(
        "INSERT INTO insight_log(download_id, at, code, values_json, count) VALUES (?1, ?2, ?3, ?4, 1)",
        params![download, at, code, json],
    )?;
    tx.execute(
        "DELETE FROM insight_log WHERE download_id = ?1 AND id NOT IN \
         (SELECT id FROM insight_log WHERE download_id = ?1 ORDER BY id DESC LIMIT ?2)",
        params![download, KEEP],
    )?;
    Ok(())
}

fn entry(row: &Row<'_>) -> rusqlite::Result<(i64, Entry, String)> {
    let at = row.get(1)?;
    let (code, json) = (row.get(2)?, row.get(3)?);
    let count = row.get(4)?;
    let values = BTreeMap::new();
    Ok((
        row.get(0)?,
        Entry {
            at,
            count,
            code,
            values,
        },
        json,
    ))
}

/// Reads a page of the diary of `download`, oldest first. A cursor that is not one from an earlier
/// answer starts at the beginning.
///
/// # Errors
/// The error of the store; [`StoreError::Damaged`] when a row has unreadable values.
pub async fn read(pool: &Pool, download: &str, cursor: Option<&str>) -> Result<Page, StoreError> {
    let after: i64 = cursor.and_then(|c| c.parse().ok()).unwrap_or(0);
    let download = download.to_owned();
    pool.read(move |db| {
        let mut statement = db.prepare(
            "SELECT id, at, code, values_json, count FROM insight_log \
             WHERE download_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
        )?;
        let rows = statement
            .query_map(params![download, after, ASK], entry)?
            .collect::<Result<Vec<_>, _>>()?;
        page(rows)
    })
    .await
}

fn page(mut rows: Vec<(i64, Entry, String)>) -> Result<Page, StoreError> {
    let more = rows.len() > PAGE;
    rows.truncate(PAGE);
    let next = rows.last().filter(|_| more).map(|(id, ..)| id.to_string());
    Ok(Page {
        items: with_values(rows)?,
        next,
    })
}

fn with_values(rows: Vec<(i64, Entry, String)>) -> Result<Vec<Entry>, StoreError> {
    rows.into_iter()
        .map(|(_, mut entry, json)| {
            entry.values = serde_json::from_str(&json).map_err(|e| damaged(&e))?;
            Ok(entry)
        })
        .collect()
}

/// The newest entries of every download that happened at `from` (Unix milliseconds) or later,
/// at most `most`, oldest first.
///
/// # Errors
/// The error of the store; [`StoreError::Damaged`] when a row has unreadable values.
pub async fn since(pool: &Pool, from: i64, most: usize) -> Result<Vec<Entry>, StoreError> {
    let most = i64::try_from(most).unwrap_or(i64::MAX);
    pool.read(move |db| {
        let mut statement = db.prepare(
            "SELECT id, at, code, values_json, count FROM insight_log \
             WHERE at >= ?1 ORDER BY at DESC, id DESC LIMIT ?2",
        )?;
        let mut rows = statement
            .query_map(params![from, most], entry)?
            .collect::<Result<Vec<_>, _>>()?;
        rows.reverse();
        with_values(rows)
    })
    .await
}
