//! The table `library_category`: one row per category, the lists as JSON.

use rusqlite::{Row, params};
use xd_store_kit::{Pool, StoreError};

use crate::domain::category::CategoryRow;

const COLUMNS: &str = "id, name, extensions, sites, root, pattern, position";

fn damaged(error: &impl ToString) -> StoreError {
    StoreError::Damaged(error.to_string())
}

fn list(json: &str) -> Result<Vec<String>, StoreError> {
    serde_json::from_str(json).map_err(|e| damaged(&e))
}

fn row(row: &Row<'_>) -> rusqlite::Result<(CategoryRow, String, String)> {
    Ok((
        CategoryRow {
            id: row.get(0)?,
            name: row.get(1)?,
            extensions: vec![],
            sites: vec![],
            root: row.get(4)?,
            pattern: row.get(5)?,
            position: row.get(6)?,
        },
        row.get(2)?,
        row.get(3)?,
    ))
}

fn whole(
    (mut category, extensions, sites): (CategoryRow, String, String),
) -> Result<CategoryRow, StoreError> {
    category.extensions = list(&extensions)?;
    category.sites = list(&sites)?;
    Ok(category)
}

/// Every category, by position and then by id.
pub(crate) async fn all(pool: &Pool) -> Result<Vec<CategoryRow>, StoreError> {
    pool.read(|db| {
        let rows = db
            .prepare(&format!(
                "SELECT {COLUMNS} FROM library_category ORDER BY position, id"
            ))
            .and_then(|mut statement| {
                statement
                    .query_map([], row)
                    .and_then(Iterator::collect::<rusqlite::Result<Vec<_>>>)
            })?;
        rows.into_iter().map(whole).collect()
    })
    .await
}

pub(crate) async fn one(pool: &Pool, id: &str) -> Result<Option<CategoryRow>, StoreError> {
    Ok(all(pool).await?.into_iter().find(|found| found.id == id))
}

/// Writes the category, a new one or a changed one.
pub(crate) async fn save(pool: &Pool, category: &CategoryRow) -> Result<(), StoreError> {
    let category = category.clone();
    let extensions = serde_json::json!(category.extensions).to_string();
    let sites = serde_json::json!(category.sites).to_string();
    pool.write(move |tx| {
        tx.execute(
            &format!("INSERT OR REPLACE INTO library_category({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"),
            params![
                category.id,
                category.name,
                extensions,
                sites,
                category.root,
                category.pattern,
                category.position
            ],
        )?;
        Ok(())
    })
    .await
}

/// What happened to a delete.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Deleted {
    Done,
    Last,
}

/// Takes a category away unless it is the last one. An id that is not there is done too.
pub(crate) async fn delete(pool: &Pool, id: &str) -> Result<Deleted, StoreError> {
    let id = id.to_owned();
    pool.write(move |tx| {
        let (count, there): (i64, i64) = tx.query_row(
            "SELECT COUNT(*), COALESCE(SUM(id = ?1), 0) FROM library_category",
            params![id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if there > 0 && count <= 1 {
            return Ok(Deleted::Last);
        }
        tx.execute("DELETE FROM library_category WHERE id = ?1", params![id])?;
        Ok(Deleted::Done)
    })
    .await
}
