//! The table `library_root`: one row per folder that was added by the user.

use rusqlite::{Row, params};
use xd_store_kit::{Pool, StoreError};

fn pair(row: &Row<'_>) -> rusqlite::Result<(String, String)> {
    row.get::<_, String>(0)
        .and_then(|id| row.get::<_, String>(1).map(|path| (id, path)))
}

/// Id and path of every added folder, oldest first.
pub(crate) async fn all(pool: &Pool) -> Result<Vec<(String, String)>, StoreError> {
    pool.read(|db| {
        db.prepare("SELECT id, path FROM library_root ORDER BY rowid")
            .and_then(|mut statement| {
                statement
                    .query_map([], pair)
                    .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            })
            .map_err(StoreError::from)
    })
    .await
}

pub(crate) async fn insert(pool: &Pool, id: &str, path: &str) -> Result<(), StoreError> {
    let (id, path) = (id.to_owned(), path.to_owned());
    pool.write(move |tx| {
        tx.execute(
            "INSERT INTO library_root(id, path) VALUES (?1, ?2)",
            params![id, path],
        )?;
        Ok(())
    })
    .await
}

/// Was there a folder to take away?
pub(crate) async fn delete(pool: &Pool, id: &str) -> Result<bool, StoreError> {
    let id = id.to_owned();
    pool.write(move |tx| {
        let rows = tx.execute("DELETE FROM library_root WHERE id = ?1", params![id])?;
        Ok(rows > 0)
    })
    .await
}
