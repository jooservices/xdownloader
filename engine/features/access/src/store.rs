//! The tables `access_user`, `access_session`, `access_client` and `access_setup_code`.

use rusqlite::{OptionalExtension, Row, params};
use xd_store_kit::{Pool, StoreError};

use crate::domain::setup::{self, Code, Step};

/// A session ends after 30 days without use, in seconds.
pub const LIFE: i64 = 30 * 24 * 3600;
/// The time of last use is written when it is older than this, in seconds, so a busy page does not
/// write on every request.
const TOUCH: i64 = 60;

/// A row of `access_user`.
pub struct User {
    pub id: String,
    pub hash: String,
    /// The user set a password, so sign-in from another device is allowed.
    pub remote: bool,
}

fn user_of(row: &Row<'_>) -> rusqlite::Result<User> {
    Ok(User {
        id: row.get(0)?,
        hash: row.get(1)?,
        remote: row.get::<_, i64>(2)? != 0,
    })
}

/// The user with this name.
pub async fn user_by_name(pool: &Pool, name: String) -> Result<Option<User>, StoreError> {
    pool.read(move |db| {
        db.query_row(
            "SELECT id, password_hash, remote FROM access_user WHERE name = ?1",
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
            "SELECT id, password_hash, remote FROM access_user WHERE id = ?1",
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

/// Whether this caller may create the first user.
pub(crate) enum Gate {
    /// No user yet, and this caller may create one.
    Ready,
    /// A user already exists.
    Done,
    /// The caller is not on this computer. `fresh` is a new code to write to the log.
    Closed { fresh: Option<String> },
}

/// The administrator that was just created.
pub(crate) struct Made {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) roots: Vec<String>,
}

/// One transaction: a user already there is [`Gate::Done`]; this computer may create one; another
/// device needs the code of the log. A wrong code spends a try, and the fifth writes a new code.
pub(crate) async fn gate(
    pool: &Pool,
    from_here: bool,
    given: Option<String>,
    now: i64,
) -> Result<Gate, StoreError> {
    pool.write(move |tx| decide(tx, from_here, given.as_deref(), now))
        .await
}

fn decide(
    tx: &xd_store_kit::Tx<'_>,
    from_here: bool,
    given: Option<&str>,
    now: i64,
) -> Result<Gate, StoreError> {
    if count_users(tx)? > 0 {
        return Ok(Gate::Done);
    }
    if from_here {
        return Ok(Gate::Ready);
    }
    admit(tx, given, now)
}

fn admit(tx: &xd_store_kit::Tx<'_>, given: Option<&str>, now: i64) -> Result<Gate, StoreError> {
    let row = load(tx)?;
    match setup::step(row.as_ref(), given, now) {
        Step::Allow => Ok(Gate::Ready),
        Step::Refuse => Ok(Gate::Closed { fresh: None }),
        Step::Fewer(left) => {
            spend(tx, left)?;
            Ok(Gate::Closed { fresh: None })
        }
        Step::Renew => renew(tx, now),
    }
}

fn renew(tx: &xd_store_kit::Tx<'_>, now: i64) -> Result<Gate, StoreError> {
    let code = setup::new_code();
    save(tx, &code, now.saturating_add(setup::LIFE), setup::TRIES)?;
    Ok(Gate::Closed { fresh: Some(code) })
}

/// Creates the administrator when the transaction still sees no user. `None` when one appeared
/// since the check: the other caller won.
pub(crate) async fn insert_admin(
    pool: &Pool,
    name: String,
    hash: String,
    remote: bool,
) -> Result<Option<Made>, StoreError> {
    pool.write(move |tx| insert_in(tx, &name, &hash, remote))
        .await
}

fn insert_in(
    tx: &xd_store_kit::Tx<'_>,
    name: &str,
    hash: &str,
    remote: bool,
) -> Result<Option<Made>, StoreError> {
    if count_users(tx)? > 0 {
        return Ok(None);
    }
    let roots = folder_ids(tx)?;
    let id = setup::new_id();
    add_user(tx, &id, name, hash, &roots, remote)?;
    move_downloads(tx, &id)?;
    Ok(Some(Made {
        id,
        name: name.to_string(),
        roots,
    }))
}

fn add_user(
    tx: &xd_store_kit::Tx<'_>,
    id: &str,
    name: &str,
    hash: &str,
    roots: &[String],
    remote: bool,
) -> Result<(), StoreError> {
    let stored = serde_json::Value::from(roots.to_vec()).to_string();
    tx.execute(
        "INSERT INTO access_user(id, name, password_hash, role, roots, may_delete_files, disabled, remote) \
         VALUES (?1, ?2, ?3, 'admin', ?4, 1, 0, ?5)",
        params![id, name, hash, stored, i64::from(remote)],
    )
    .map(|_| ())
    .map_err(StoreError::from)
}

fn move_downloads(tx: &xd_store_kit::Tx<'_>, id: &str) -> Result<(), StoreError> {
    if present(tx, "core_download") {
        tx.execute(
            "UPDATE core_download SET owner = ?1 WHERE owner = 'local'",
            params![id],
        )
        .map(|_| ())
        .map_err(StoreError::from)?;
    }
    Ok(())
}

fn folder_ids(tx: &xd_store_kit::Tx<'_>) -> Result<Vec<String>, StoreError> {
    if !present(tx, "library_root") {
        return Ok(Vec::new());
    }
    let mut statement = tx
        .prepare("SELECT id FROM library_root ORDER BY id")
        .map_err(StoreError::from)?;
    statement
        .query_map([], |row| row.get(0))
        .and_then(Iterator::collect)
        .map_err(StoreError::from)
}

fn present(tx: &xd_store_kit::Tx<'_>, name: &str) -> bool {
    tx.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |_| Ok(1_i64),
    )
    .is_ok()
}

/// Writes one setup code when remote access is on, no user exists and no code is still valid.
/// The code, when a new one was written.
pub(crate) async fn publish(pool: &Pool, now: i64) -> Result<Option<String>, StoreError> {
    pool.write(move |tx| publish_in(tx, now)).await
}

fn publish_in(tx: &xd_store_kit::Tx<'_>, now: i64) -> Result<Option<String>, StoreError> {
    if count_users(tx)? > 0 {
        return Ok(None);
    }
    if still_alive(tx, now)? {
        return Ok(None);
    }
    let code = setup::new_code();
    save(tx, &code, now.saturating_add(setup::LIFE), setup::TRIES)?;
    Ok(Some(code))
}

fn still_alive(tx: &xd_store_kit::Tx<'_>, now: i64) -> Result<bool, StoreError> {
    Ok(load(tx)?.is_some_and(|row| setup::alive(&row, now)))
}

fn count_users(tx: &xd_store_kit::Tx<'_>) -> Result<i64, StoreError> {
    tx.query_row("SELECT COUNT(*) FROM access_user", [], |row| row.get(0))
        .map_err(StoreError::from)
}

/// True when at least one user exists in `access_user`.
pub(crate) async fn has_users(pool: &Pool) -> Result<bool, StoreError> {
    pool.read(|db| {
        let count: i64 = db.query_row("SELECT COUNT(*) FROM access_user", [], |row| row.get(0))?;
        Ok(count > 0)
    })
    .await
}

fn load(tx: &xd_store_kit::Tx<'_>) -> Result<Option<Code>, StoreError> {
    tx.query_row(
        "SELECT code, expires_at, tries_left FROM access_setup_code",
        [],
        read_code,
    )
    .optional()
    .map_err(StoreError::from)
}

fn read_code(row: &Row<'_>) -> rusqlite::Result<Code> {
    Ok(Code {
        code: row.get(0)?,
        expires_at: row.get(1)?,
        tries_left: row.get(2)?,
    })
}

fn save(
    tx: &xd_store_kit::Tx<'_>,
    code: &str,
    expires_at: i64,
    tries: i64,
) -> Result<(), StoreError> {
    clear_code(tx)?;
    insert_code(tx, code, expires_at, tries)
}

fn clear_code(tx: &xd_store_kit::Tx<'_>) -> Result<(), StoreError> {
    tx.execute("DELETE FROM access_setup_code", [])
        .map(|_| ())
        .map_err(StoreError::from)
}

fn insert_code(
    tx: &xd_store_kit::Tx<'_>,
    code: &str,
    expires_at: i64,
    tries: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO access_setup_code(code, expires_at, tries_left) VALUES (?1, ?2, ?3)",
        params![code, expires_at, tries],
    )
    .map(|_| ())
    .map_err(StoreError::from)
}

fn spend(tx: &xd_store_kit::Tx<'_>, left: i64) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE access_setup_code SET tries_left = ?1",
        params![left],
    )
    .map(|_| ())
    .map_err(StoreError::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn db() -> (tempfile::TempDir, Pool) {
        let dir = tempfile::TempDir::new().unwrap();
        let opened = xd_store_kit::open(&dir.path().join("xd.db")).await.unwrap();
        crate::prepare(&opened).await.unwrap();
        (dir, opened)
    }

    async fn run(pool: &Pool, sql: &str) {
        let sql = sql.to_string();
        pool.write(move |tx| {
            tx.execute_batch(&sql)?;
            Ok(())
        })
        .await
        .unwrap();
    }

    async fn expires(pool: &Pool) -> i64 {
        pool.read(|db| {
            Ok(
                db.query_row("SELECT expires_at FROM access_setup_code", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap()
    }

    async fn codes(pool: &Pool) -> i64 {
        pool.read(|db| {
            Ok(
                db.query_row("SELECT COUNT(*) FROM access_setup_code", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap()
    }

    #[test]
    fn a_code_row_is_read_and_a_null_column_is_not() {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let read = |sql: &str| db.query_row(sql, [], read_code);
        let row = read("SELECT '482917', 10, 5").unwrap();
        assert_eq!(
            (row.code, row.expires_at, row.tries_left),
            ("482917".to_string(), 10, 5)
        );
        assert!(read("SELECT NULL, 10, 5").is_err());
        assert!(read("SELECT '482917', NULL, 5").is_err());
        assert!(read("SELECT '482917', 10, NULL").is_err());
    }

    #[tokio::test]
    async fn the_first_insert_wins_and_a_second_one_finds_the_user() {
        let (_dir, pool) = db().await;
        assert!(!has_users(&pool).await.unwrap());
        let made = insert_admin(&pool, "an".to_string(), "hash".to_string(), true)
            .await
            .unwrap()
            .unwrap();
        assert!(has_users(&pool).await.unwrap());
        assert!(made.id.starts_with("us_"));
        assert!(made.roots.is_empty());
        assert!(
            insert_admin(&pool, "be".to_string(), "hash".to_string(), false)
                .await
                .unwrap()
                .is_none()
        );
    }

    #[tokio::test]
    async fn folders_are_kept_in_order_and_downloads_of_local_move() {
        let (_dir, pool) = db().await;
        run(
            &pool,
            "CREATE TABLE library_root(id TEXT); \
             INSERT INTO library_root(id) VALUES ('root_b'), ('root_a'); \
             CREATE TABLE core_download(id TEXT, owner TEXT); \
             INSERT INTO core_download(id, owner) VALUES ('dl_a', 'local'), ('dl_b', 'other')",
        )
        .await;
        let made = insert_admin(&pool, "an".to_string(), "hash".to_string(), false)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(made.roots, ["root_a".to_string(), "root_b".to_string()]);
        let owners: Vec<(String, String)> = pool
            .read(|db| {
                let mut statement =
                    db.prepare("SELECT id, owner FROM core_download ORDER BY id")?;
                statement
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
                    .and_then(Iterator::collect)
                    .map_err(StoreError::from)
            })
            .await
            .unwrap();
        assert_eq!(
            owners,
            [
                ("dl_a".to_string(), made.id),
                ("dl_b".to_string(), "other".to_string())
            ]
        );
    }

    #[tokio::test]
    async fn a_folder_table_without_ids_or_with_a_null_id_fails() {
        let (_dir, pool) = db().await;
        run(&pool, "CREATE TABLE library_root(path TEXT)").await;
        assert!(
            insert_admin(&pool, "an".to_string(), "hash".to_string(), true)
                .await
                .is_err()
        );
        let (_dir, pool) = db().await;
        run(
            &pool,
            "CREATE TABLE library_root(id TEXT); INSERT INTO library_root(id) VALUES (NULL)",
        )
        .await;
        assert!(
            insert_admin(&pool, "an".to_string(), "hash".to_string(), true)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn downloads_without_an_owner_and_a_blocked_insert_fail() {
        let (_dir, pool) = db().await;
        run(&pool, "CREATE TABLE core_download(id TEXT)").await;
        assert!(
            insert_admin(&pool, "an".to_string(), "hash".to_string(), true)
                .await
                .is_err()
        );
        let (_dir, pool) = db().await;
        run(
            &pool,
            "CREATE TRIGGER block_user BEFORE INSERT ON access_user BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .await;
        assert!(
            insert_admin(&pool, "an".to_string(), "hash".to_string(), true)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_code_is_written_once_until_it_expires() {
        let (_dir, pool) = db().await;
        let first = publish(&pool, 1_000).await.unwrap().unwrap();
        assert_eq!(first.len(), 6);
        assert_eq!(expires(&pool).await, 1_000 + setup::LIFE);
        assert!(publish(&pool, 1_000).await.unwrap().is_none());
        let replaced = publish(&pool, 1_000 + setup::LIFE).await.unwrap().unwrap();
        assert_eq!(replaced.len(), 6);
        assert_ne!(replaced, first);
        insert_admin(&pool, "an".to_string(), "hash".to_string(), true)
            .await
            .unwrap();
        assert!(publish(&pool, 0).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_code_near_the_end_of_time_does_not_overflow() {
        let (_dir, pool) = db().await;
        assert!(publish(&pool, i64::MAX).await.unwrap().is_some());
        assert_eq!(expires(&pool).await, i64::MAX);
    }

    #[tokio::test]
    async fn this_computer_may_start_and_a_user_stops_everyone() {
        let (_dir, pool) = db().await;
        assert!(matches!(
            gate(&pool, true, None, 1).await.unwrap(),
            Gate::Ready
        ));
        insert_admin(&pool, "an".to_string(), "hash".to_string(), true)
            .await
            .unwrap();
        assert!(matches!(
            gate(&pool, true, None, 1).await.unwrap(),
            Gate::Done
        ));
        assert!(matches!(
            gate(&pool, false, Some("482917".to_string()), 1)
                .await
                .unwrap(),
            Gate::Done
        ));
    }

    #[tokio::test]
    async fn another_device_needs_the_code_and_a_wrong_one_spends_a_try() {
        let (_dir, pool) = db().await;
        assert!(matches!(
            gate(&pool, false, None, 1).await.unwrap(),
            Gate::Closed { fresh: None }
        ));
        assert_eq!(codes(&pool).await, 0);
        let code = publish(&pool, 1_000).await.unwrap().unwrap();
        assert!(matches!(
            gate(&pool, false, Some("000000".to_string()), 1_000)
                .await
                .unwrap(),
            Gate::Closed { fresh: None }
        ));
        assert!(matches!(
            gate(&pool, false, Some(code), 1_000).await.unwrap(),
            Gate::Ready
        ));
    }

    #[tokio::test]
    async fn the_last_wrong_code_and_an_old_code_are_replaced() {
        let (_dir, pool) = db().await;
        let code = publish(&pool, 1_000).await.unwrap().unwrap();
        run(&pool, "UPDATE access_setup_code SET tries_left = 1").await;
        assert!(matches!(
            gate(&pool, false, Some("000000".to_string()), 1_000)
                .await
                .unwrap(),
            Gate::Closed { fresh: Some(_) }
        ));
        let fresh: String = pool
            .read(
                |db| Ok(db.query_row("SELECT code FROM access_setup_code", [], |row| row.get(0))?),
            )
            .await
            .unwrap();
        assert_ne!(fresh, code);
        run(&pool, "UPDATE access_setup_code SET expires_at = 0").await;
        assert!(matches!(
            gate(&pool, false, Some(fresh), 1_000).await.unwrap(),
            Gate::Closed { fresh: Some(_) }
        ));
    }

    #[tokio::test]
    async fn a_broken_code_table_fails_the_check_and_the_replacement() {
        let (_dir, pool) = db().await;
        run(&pool, "DROP TABLE access_user").await;
        assert!(gate(&pool, true, None, 1).await.is_err());
        let (_dir, pool) = db().await;
        run(&pool, "DROP TABLE access_setup_code").await;
        assert!(gate(&pool, false, None, 1).await.is_err());
        let (_dir, pool) = db().await;
        publish(&pool, 1_000).await.unwrap();
        run(
            &pool,
            "CREATE TRIGGER block_update BEFORE UPDATE ON access_setup_code BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .await;
        assert!(
            gate(&pool, false, Some("000000".to_string()), 1_000)
                .await
                .is_err()
        );
        let (_dir, pool) = db().await;
        publish(&pool, 1_000).await.unwrap();
        run(&pool, "UPDATE access_setup_code SET expires_at = 0").await;
        run(
            &pool,
            "CREATE TRIGGER block_delete BEFORE DELETE ON access_setup_code BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .await;
        assert!(gate(&pool, false, None, 1_000).await.is_err());
        let (_dir, pool) = db().await;
        run(
            &pool,
            "CREATE TRIGGER block_insert BEFORE INSERT ON access_setup_code BEGIN SELECT RAISE(ABORT, 'no'); END",
        )
        .await;
        assert!(publish(&pool, 1).await.is_err());
    }
}
