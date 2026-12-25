//! The tables `access_user` and `access_session`.

use rusqlite::{OptionalExtension, Row, params};
use xd_store_kit::{Pool, StoreError};

/// A session ends after 30 days without use, in seconds.
pub const LIFE: i64 = 30 * 24 * 3600;
/// The time of last use is written when it is older than this, in seconds, so a busy page does not
/// write on every request.
const TOUCH: i64 = 60;

/// A row of `access_user`.
pub struct User {
    pub id: String,
    pub hash: String,
}

fn user_of(row: &Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        id: row.get(0)?,
        hash: row.get(1)?,
    })
}

/// The user with this name.
pub async fn user_by_name(pool: &Pool, name: String) -> Result<Option<User>, StoreError> {
    pool.read(move |db| {
        db.query_row(
            "SELECT id, password_hash FROM access_user WHERE name = ?1",
            params![name],
            user_of,
        )
        .optional()
        .map_err(StoreError::from)
    })
    .await
}

/// The user with this id.
pub async fn user_by_id(pool: &Pool, id: String) -> Result<Option<User>, StoreError> {
    pool.read(move |db| {
        db.query_row(
            "SELECT id, password_hash FROM access_user WHERE id = ?1",
            params![id],
            user_of,
        )
        .optional()
        .map_err(StoreError::from)
    })
    .await
}

/// Starts a session of `user` and forgets the sessions that have ended.
pub async fn open(pool: &Pool, hash: [u8; 32], user: String, now: i64) -> Result<(), StoreError> {
    pool.write(move |tx| {
        tx.execute(
            "DELETE FROM access_session WHERE used_at < ?1",
            params![now - LIFE],
        )?;
        tx.execute(
            "INSERT INTO access_session(hash, user, created_at, used_at) VALUES (?1, ?2, ?3, ?3)",
            params![hash.to_vec(), user, now],
        )?;
        Ok(())
    })
    .await
}

/// The user of a session and the stored role of the user, when the session is open at `now`. The
/// time of use moves forward; a session that has ended is deleted.
pub async fn find(
    pool: &Pool,
    hash: [u8; 32],
    now: i64,
) -> Result<Option<(String, Option<String>)>, StoreError> {
    let key = hash.to_vec();
    let row: Option<(String, i64, Option<String>)> = pool
        .read(move |db| {
            db.query_row(
                "SELECT s.user, s.used_at, u.role FROM access_session s \
                 LEFT JOIN access_user u ON u.id = s.user WHERE s.hash = ?1",
                params![key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .map_err(StoreError::from)
        })
        .await?;
    let Some((user, used, role)) = row else {
        return Ok(None);
    };
    if now - used > LIFE {
        close(pool, hash).await?;
        return Ok(None);
    }
    if now - used >= TOUCH {
        touch(pool, hash, now).await?;
    }
    Ok(Some((user, role)))
}

async fn touch(pool: &Pool, hash: [u8; 32], now: i64) -> Result<(), StoreError> {
    pool.write(move |tx| {
        tx.execute(
            "UPDATE access_session SET used_at = ?1 WHERE hash = ?2",
            params![now, hash.to_vec()],
        )?;
        Ok(())
    })
    .await
}

/// Ends a session.
pub async fn close(pool: &Pool, hash: [u8; 32]) -> Result<(), StoreError> {
    pool.write(move |tx| {
        tx.execute(
            "DELETE FROM access_session WHERE hash = ?1",
            params![hash.to_vec()],
        )?;
        Ok(())
    })
    .await
}

/// Keeps a new password hash of the user and ends every session of the user but `keep`, in one
/// transaction.
pub async fn change_password(
    pool: &Pool,
    user: String,
    password_hash: String,
    keep: [u8; 32],
) -> Result<(), StoreError> {
    pool.write(move |tx| {
        tx.execute(
            "UPDATE access_user SET password_hash = ?1 WHERE id = ?2",
            params![password_hash, user],
        )?;
        tx.execute(
            "DELETE FROM access_session WHERE user = ?1 AND hash <> ?2",
            params![user, keep.to_vec()],
        )?;
        Ok(())
    })
    .await
}

/// A row of `access_client`, without the hash.
#[derive(Clone)]
pub struct Client {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub role: String,
    pub scope: String,
    /// The user who made the key; downloads added with the key are theirs.
    pub owner: String,
    pub created_at: i64,
    pub last_used_at: Option<i64>,
}

const CLIENT: &str = "id, name, kind, role, scope, owner, created_at, last_used_at";

fn client_of(row: &Row<'_>) -> rusqlite::Result<Client> {
    Ok(Client {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        role: row.get(3)?,
        scope: row.get(4)?,
        owner: row.get(5)?,
        created_at: row.get(6)?,
        last_used_at: row.get(7)?,
    })
}

/// Keeps a new client and the hash of its key.
pub async fn add_client(pool: &Pool, client: Client, hash: [u8; 32]) -> Result<(), StoreError> {
    pool.write(move |tx| {
        tx.execute(
            "INSERT INTO access_client(id, name, kind, role, scope, owner, hash, created_at, last_used_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL)",
            params![
                client.id,
                client.name,
                client.kind,
                client.role,
                client.scope,
                client.owner,
                hash.to_vec(),
                client.created_at
            ],
        )?;
        Ok(())
    })
    .await
}

/// Every client, the oldest first.
pub async fn clients(pool: &Pool) -> Result<Vec<Client>, StoreError> {
    pool.read(|db| {
        let mut statement = db.prepare(&format!(
            "SELECT {CLIENT} FROM access_client ORDER BY created_at, id"
        ))?;
        statement
            .query_map([], client_of)
            .and_then(Iterator::collect)
            .map_err(StoreError::from)
    })
    .await
}

/// The client of a key, when there is one. The time of last use is written when it is not there
/// or is older than a minute.
pub async fn find_client(
    pool: &Pool,
    hash: [u8; 32],
    now: i64,
) -> Result<Option<Client>, StoreError> {
    let key = hash.to_vec();
    let found: Option<Client> = pool
        .read(move |db| {
            db.query_row(
                &format!("SELECT {CLIENT} FROM access_client WHERE hash = ?1"),
                params![key],
                client_of,
            )
            .optional()
            .map_err(StoreError::from)
        })
        .await?;
    let Some(mut client) = found else {
        return Ok(None);
    };
    if client.last_used_at.is_none_or(|last| now - last >= TOUCH) {
        let id = client.id.clone();
        pool.write(move |tx| {
            tx.execute(
                "UPDATE access_client SET last_used_at = ?1 WHERE id = ?2",
                params![now, id],
            )?;
            Ok(())
        })
        .await?;
        client.last_used_at = Some(now);
    }
    Ok(Some(client))
}

/// Deletes a client with its key. It is false when there is none with this id.
pub async fn delete_client(pool: &Pool, id: String) -> Result<bool, StoreError> {
    pool.write(move |tx| {
        let rows = tx.execute("DELETE FROM access_client WHERE id = ?1", params![id])?;
        Ok(rows > 0)
    })
    .await
}
