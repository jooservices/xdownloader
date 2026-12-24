//! The table `library_remote`: one row per connection, the fields as JSON.

use rusqlite::{OptionalExtension, Row, params};
use xd_store_kit::{Pool, StoreError};

use crate::remote::{Fields, Remote};

/// The user of every connection until users exist.
pub(crate) const OWNER: &str = "local";

fn damaged(error: &impl ToString) -> StoreError {
    StoreError::Damaged(error.to_string())
}

fn remote(id: String, json: &str) -> Result<Remote, StoreError> {
    let fields: Fields = serde_json::from_str(json).map_err(|e| damaged(&e))?;
    Ok(Remote { id, fields })
}

fn pair(row: &Row<'_>) -> rusqlite::Result<(String, String)> {
    row.get::<_, String>(0)
        .and_then(|id| row.get::<_, String>(1).map(|json| (id, json)))
}

pub(crate) async fn all(pool: &Pool) -> Result<Vec<Remote>, StoreError> {
    pool.read(|db| {
        let rows = db
            .prepare("SELECT id, json FROM library_remote WHERE owner = ?1 ORDER BY rowid")
            .and_then(|mut statement| {
                statement
                    .query_map(params![OWNER], pair)
                    .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            })?;
        rows.into_iter()
            .map(|(id, json)| remote(id, &json))
            .collect()
    })
    .await
}

pub(crate) async fn one(pool: &Pool, id: &str) -> Result<Option<Remote>, StoreError> {
    let id = id.to_owned();
    pool.read(move |db| {
        let row: Option<String> = db
            .query_row(
                "SELECT json FROM library_remote WHERE id = ?1 AND owner = ?2",
                params![id, OWNER],
                |row| row.get(0),
            )
            .optional()?;
        row.map(|json| remote(id, &json)).transpose()
    })
    .await
}

pub(crate) async fn insert(pool: &Pool, remote: &Remote) -> Result<(), StoreError> {
    let (id, json) = (
        remote.id.clone(),
        serde_json::json!(remote.fields).to_string(),
    );
    pool.write(move |tx| {
        tx.execute(
            "INSERT INTO library_remote(id, owner, json) VALUES (?1, ?2, ?3)",
            params![id, OWNER, json],
        )?;
        Ok(())
    })
    .await
}

pub(crate) async fn update(pool: &Pool, remote: &Remote) -> Result<(), StoreError> {
    let (id, json) = (
        remote.id.clone(),
        serde_json::json!(remote.fields).to_string(),
    );
    pool.write(move |tx| {
        tx.execute(
            "UPDATE library_remote SET json = ?1 WHERE id = ?2 AND owner = ?3",
            params![json, id, OWNER],
        )?;
        Ok(())
    })
    .await
}

/// Was there a connection to remove?
pub(crate) async fn delete(pool: &Pool, id: &str) -> Result<bool, StoreError> {
    let id = id.to_owned();
    pool.write(move |tx| {
        let rows = tx.execute(
            "DELETE FROM library_remote WHERE id = ?1 AND owner = ?2",
            params![id, OWNER],
        )?;
        Ok(rows > 0)
    })
    .await
}
