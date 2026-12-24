//! The tables `insight_daily` and `insight_seen`: what was loaded per day, site and lane.
use rusqlite::{Connection, params};
use xd_store_kit::{Migration, Pool, StoreError};

/// The migration that creates the tables.
pub(crate) const MIGRATION: Migration = Migration {
    module: crate::MODULE,
    version: 2,
    sql: "CREATE TABLE insight_daily(day TEXT, site TEXT, lane TEXT, bytes INTEGER, files INTEGER, \
          retries INTEGER, saved_seconds INTEGER, running_seconds INTEGER, \
          faster_weighted INTEGER, faster_bytes INTEGER, PRIMARY KEY(day, site, lane));\
          CREATE TABLE insight_seen(event_id INTEGER PRIMARY KEY)",
};

/// What one finished download added to one lane of one day and site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Add {
    /// The day, `YYYY-MM-DD`.
    pub day: String,
    /// The site the file came from.
    pub site: String,
    /// The lane.
    pub lane: String,
    /// Bytes loaded.
    pub bytes: u64,
    /// Files finished (counted on the main lane only).
    pub files: u64,
    /// Seconds that the other lanes saved (main lane only).
    pub saved_seconds: u64,
    /// Seconds in which the lane loaded.
    pub running_seconds: u64,
    /// Percent faster than the main lane, times the bytes of the lane; 0 for the main lane.
    pub faster_weighted: u64,
    /// Bytes of the lane that count for `faster_weighted`.
    pub faster_bytes: u64,
}

/// What was added in one day, site and lane or in a whole period.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sums {
    /// Bytes.
    pub bytes: i64,
    /// Files.
    pub files: i64,
    /// Failed tries.
    pub retries: i64,
    /// Seconds saved.
    pub saved_seconds: i64,
    /// Seconds running.
    pub running_seconds: i64,
    /// Percent times bytes.
    pub faster_weighted: i64,
    /// Bytes behind `faster_weighted`.
    pub faster_bytes: i64,
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Marks an event as seen; `false` when it was seen before.
fn first_time(tx: &Connection, event: i64) -> Result<bool, StoreError> {
    let changed = tx.execute(
        "INSERT OR IGNORE INTO insight_seen(event_id) VALUES (?1)",
        params![event],
    )?;
    Ok(changed > 0)
}

fn add_one(tx: &Connection, add: &Add, retries: u64) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO insight_daily(day, site, lane, bytes, files, retries, saved_seconds, \
         running_seconds, faster_weighted, faster_bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
         ON CONFLICT(day, site, lane) DO UPDATE SET bytes = bytes + excluded.bytes, \
         files = files + excluded.files, retries = retries + excluded.retries, \
         saved_seconds = saved_seconds + excluded.saved_seconds, \
         running_seconds = running_seconds + excluded.running_seconds, \
         faster_weighted = faster_weighted + excluded.faster_weighted, \
         faster_bytes = faster_bytes + excluded.faster_bytes",
        params![
            add.day,
            add.site,
            add.lane,
            signed(add.bytes),
            signed(add.files),
            signed(retries),
            signed(add.saved_seconds),
            signed(add.running_seconds),
            signed(add.faster_weighted),
            signed(add.faster_bytes),
        ],
    )?;
    Ok(())
}

/// How many times the diary of `download` noted a retry.
fn retries_of(tx: &Connection, download: &str) -> Result<u64, StoreError> {
    let count: i64 = tx.query_row(
        "SELECT COALESCE(SUM(count), 0) FROM insight_log WHERE download_id = ?1 AND code = 'download.retry'",
        params![download],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// Adds the lanes of one finished download, once per event number. The retries of the download
/// from the diary go to the lane that has `files` set.
///
/// Returns `false` when the event was seen before and nothing was added.
///
/// # Errors
/// The error of the store.
pub async fn add_once(
    pool: &Pool,
    event: i64,
    download: &str,
    adds: Vec<Add>,
) -> Result<bool, StoreError> {
    let download = download.to_owned();
    pool.write(move |tx| {
        if !first_time(tx, event)? {
            return Ok(false);
        }
        let retries = retries_of(tx, &download)?;
        for add in &adds {
            add_one(tx, add, if add.files > 0 { retries } else { 0 })?;
        }
        Ok(true)
    })
    .await
}

/// The sums of one period: `(day, bytes)` per day, `(site, bytes)` of the ten largest sites,
/// `(lane, sums)` per lane and the total.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Period {
    /// Bytes per day with data.
    pub days: Vec<(String, i64)>,
    /// The ten largest sites.
    pub sites: Vec<(String, i64)>,
    /// Sums per lane.
    pub lanes: Vec<(String, Sums)>,
    /// Sums of everything.
    pub total: Sums,
}

fn sums(row: &rusqlite::Row<'_>, from: usize) -> rusqlite::Result<Sums> {
    Ok(Sums {
        bytes: row.get(from)?,
        files: row.get(from + 1)?,
        retries: row.get(from + 2)?,
        saved_seconds: row.get(from + 3)?,
        running_seconds: row.get(from + 4)?,
        faster_weighted: row.get(from + 5)?,
        faster_bytes: row.get(from + 6)?,
    })
}

const SUMS: &str = "COALESCE(SUM(bytes), 0), COALESCE(SUM(files), 0), COALESCE(SUM(retries), 0), \
    COALESCE(SUM(saved_seconds), 0), COALESCE(SUM(running_seconds), 0), \
    COALESCE(SUM(faster_weighted), 0), COALESCE(SUM(faster_bytes), 0)";

fn pairs(
    db: &Connection,
    key: &str,
    extra: &str,
    range: (&str, &str),
) -> Result<Vec<(String, i64)>, StoreError> {
    let sql = format!(
        "SELECT {key}, SUM(bytes) AS total FROM insight_daily WHERE day BETWEEN ?1 AND ?2 \
         GROUP BY {key} {extra}"
    );
    let mut statement = db.prepare(&sql)?;
    let rows = statement
        .query_map(params![range.0, range.1], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

fn lanes(db: &Connection, range: (&str, &str)) -> Result<Vec<(String, Sums)>, StoreError> {
    let sql = format!(
        "SELECT lane, {SUMS} FROM insight_daily WHERE day BETWEEN ?1 AND ?2 \
         GROUP BY lane ORDER BY SUM(bytes) DESC, lane"
    );
    let mut statement = db.prepare(&sql)?;
    let rows = statement
        .query_map(params![range.0, range.1], |r| Ok((r.get(0)?, sums(r, 1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The sums of the days from `from` to `to` (both `YYYY-MM-DD`, both included).
///
/// # Errors
/// The error of the store.
pub async fn period(pool: &Pool, from: &str, to: &str) -> Result<Period, StoreError> {
    let (from, to) = (from.to_owned(), to.to_owned());
    pool.read(move |db| {
        let range = (from.as_str(), to.as_str());
        let total = db.query_row(
            &format!("SELECT {SUMS} FROM insight_daily WHERE day BETWEEN ?1 AND ?2"),
            params![range.0, range.1],
            |r| sums(r, 0),
        )?;
        Ok(Period {
            days: pairs(db, "day", "ORDER BY day", range)?,
            sites: pairs(db, "site", "ORDER BY total DESC, site LIMIT 10", range)?,
            lanes: lanes(db, range)?,
            total,
        })
    })
    .await
}
