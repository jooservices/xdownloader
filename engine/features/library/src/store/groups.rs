//! The table `library_group`: one row per bundle of downloads.

use rusqlite::{OptionalExtension, Row, params};
use xd_store_kit::{Pool, StoreError};

/// A stored bundle row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroupRow {
    pub id: String,
    pub owner: String,
    pub name: String,
}

fn from_row(row: &Row<'_>) -> rusqlite::Result<GroupRow> {
    Ok(GroupRow {
        id: row.get(0)?,
        owner: row.get(1)?,
        name: row.get(2)?,
    })
}

/// Lists all bundles in creation order, optionally limited to one owner.
pub(crate) async fn all_groups(
    pool: &Pool,
    owner: Option<&str>,
) -> Result<Vec<GroupRow>, StoreError> {
    let owner = owner.map(str::to_owned);
    pool.read(move |db| {
        if let Some(owner) = owner {
            let mut stmt = db.prepare(
                "SELECT id, owner, name FROM library_group WHERE owner = ?1 ORDER BY rowid",
            )?;
            let rows = stmt.query_map(params![owner], from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(StoreError::from)
        } else {
            let mut stmt =
                db.prepare("SELECT id, owner, name FROM library_group ORDER BY rowid")?;
            let rows = stmt.query_map([], from_row)?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(StoreError::from)
        }
    })
    .await
}

/// Looks up one bundle by its id.
pub(crate) async fn one_group(pool: &Pool, id: &str) -> Result<Option<GroupRow>, StoreError> {
    let id = id.to_owned();
    pool.read(move |db| {
        db.query_row(
            "SELECT id, owner, name FROM library_group WHERE id = ?1",
            params![id],
            from_row,
        )
        .optional()
        .map_err(StoreError::from)
    })
    .await
}

/// Inserts a new bundle row.
pub(crate) async fn insert_group(pool: &Pool, row: &GroupRow) -> Result<(), StoreError> {
    let (id, owner, name) = (row.id.clone(), row.owner.clone(), row.name.clone());
    pool.write(move |tx| {
        tx.execute(
            "INSERT INTO library_group(id, owner, name) VALUES (?1, ?2, ?3)",
            params![id, owner, name],
        )?;
        Ok(())
    })
    .await
}

/// Renames an existing bundle; returns whether a row was updated.
pub(crate) async fn rename_group(pool: &Pool, id: &str, name: &str) -> Result<bool, StoreError> {
    let (id, name) = (id.to_owned(), name.to_owned());
    pool.write(move |tx| {
        let rows = tx.execute(
            "UPDATE library_group SET name = ?1 WHERE id = ?2",
            params![name, id],
        )?;
        Ok(rows > 0)
    })
    .await
}

/// Deletes a bundle row; returns whether a row was deleted.
pub(crate) async fn delete_group(pool: &Pool, id: &str) -> Result<bool, StoreError> {
    let id = id.to_owned();
    pool.write(move |tx| {
        let rows = tx.execute("DELETE FROM library_group WHERE id = ?1", params![id])?;
        Ok(rows > 0)
    })
    .await
}
