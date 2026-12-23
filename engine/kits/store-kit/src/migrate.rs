//! Migrations: a table of finished ones, run per module in one transaction.

use std::collections::BTreeSet;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

use crate::{Pool, StoreError};

/// One step of the tables of a module. Its tables must start with `<module>_`.
pub struct Migration {
    pub module: &'static str,
    pub version: u32,
    pub sql: &'static str,
}

const CREATE_LOG: &str = "CREATE TABLE IF NOT EXISTS kit_migration(module TEXT, version INTEGER, \
    applied_at INTEGER, checksum TEXT, PRIMARY KEY(module, version))";

/// FNV-1a over the text, in hex; stable on every platform and release.
fn checksum(sql: &str) -> String {
    let hash = sql.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{hash:016x}")
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn tables(connection: &Connection) -> Result<BTreeSet<String>, StoreError> {
    let mut statement =
        connection.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
    let names = statement.query_map([], |row| row.get::<_, String>(0))?;
    Ok(names.collect::<Result<_, _>>()?)
}

fn applied(connection: &Connection, module: &str) -> Result<u32, StoreError> {
    Ok(connection.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM kit_migration WHERE module = ?1",
        params![module],
        |row| row.get(0),
    )?)
}

fn run_one(
    connection: &Connection,
    module: &str,
    (version, sql): (u32, &str),
) -> Result<(), StoreError> {
    let before = tables(connection)?;
    connection.execute_batch(sql)?;
    let prefix = format!("{module}_");
    let foreign = tables(connection)?.into_iter().find(|name| {
        !before.contains(name) && !name.starts_with(&prefix) && !name.starts_with("sqlite_")
    });
    if let Some(name) = foreign {
        return Err(StoreError::Sql(format!("{name} must start with {prefix}")));
    }
    connection.execute(
        "INSERT INTO kit_migration(module, version, applied_at, checksum) VALUES (?1, ?2, ?3, ?4)",
        params![module, version, now(), checksum(sql)],
    )?;
    Ok(())
}

/// Run the missing migrations of `module` in one transaction and return the version reached.
///
/// Migrations of other modules in `all` are ignored. When one fails, none of them is kept.
///
/// # Errors
/// [`StoreError::Newer`] when the file is ahead of `all`; [`StoreError::Sql`] when a statement
/// fails or creates a table without the prefix `<module>_`.
pub async fn migrate(pool: &Pool, module: &str, all: &[Migration]) -> Result<u32, StoreError> {
    let mut mine: Vec<(u32, &'static str)> = all
        .iter()
        .filter(|m| m.module == module)
        .map(|m| (m.version, m.sql))
        .collect();
    mine.sort_unstable_by_key(|(version, _)| *version);
    let module = module.to_owned();
    pool.write(move |tx| {
        tx.execute_batch(CREATE_LOG)?;
        let found = applied(tx, &module)?;
        let supported = mine.last().map_or(0, |(version, _)| *version);
        if found > supported {
            return Err(StoreError::Newer { found, supported });
        }
        for step in mine.iter().filter(|(version, _)| *version > found) {
            run_one(tx, &module, *step)?;
        }
        Ok(supported.max(found))
    })
    .await
}
