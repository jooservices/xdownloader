use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, to_bytes};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use rusqlite::{OptionalExtension, params};
use serde_json::json;
use tokio::sync::OwnedMutexGuard;
use xd_store_kit::{Pool, StoreError};

use crate::Problem;

/// How long an answer is kept for its key.
const KEEP_SECONDS: i64 = 24 * 60 * 60;

const CREATE: &str = "CREATE TABLE IF NOT EXISTS kit_idempotency(scope TEXT, key TEXT, \
    body_hash BLOB, status INTEGER, headers TEXT, body BLOB, at INTEGER, PRIMARY KEY(scope, key)); \
    CREATE INDEX IF NOT EXISTS kit_idempotency_at ON kit_idempotency(at)";

/// The scope of a key: a key belongs to the user, the method and the path of the request.
#[must_use]
pub fn scope(user: &str, method: &str, path: &str) -> String {
    format!("{user}\n{method}\n{path}")
}

/// An answer as kept in the table.
struct Kept {
    body_hash: Vec<u8>,
    status: i64,
    headers: String,
    body: Vec<u8>,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
        })
}

fn damaged(error: impl ToString) -> StoreError {
    StoreError::Sql(error.to_string())
}

/// The answer kept for the key, when it is not older than 24 hours. The table is created when it
/// is missing and the old answers of every key are removed.
async fn lookup(pool: &Pool, scope: &str, key: &str) -> Result<Option<Kept>, StoreError> {
    let (scope, key) = (scope.to_owned(), key.to_owned());
    let oldest = now() - KEEP_SECONDS;
    pool.write(move |tx| {
        tx.execute_batch(CREATE)?;
        tx.execute("DELETE FROM kit_idempotency WHERE at < ?1", params![oldest])?;
        Ok(tx
            .query_row(
                "SELECT body_hash, status, headers, body FROM kit_idempotency \
                 WHERE scope = ?1 AND key = ?2",
                params![scope, key],
                |row| {
                    Ok(Kept {
                        body_hash: row.get(0)?,
                        status: row.get(1)?,
                        headers: row.get(2)?,
                        body: row.get(3)?,
                    })
                },
            )
            .optional()?)
    })
    .await
}

async fn keep(
    pool: &Pool,
    scope: &str,
    key: &str,
    hash: [u8; 32],
    kept: Kept,
) -> Result<(), StoreError> {
    let (scope, key) = (scope.to_owned(), key.to_owned());
    pool.write(move |tx| {
        tx.execute(
            "INSERT OR REPLACE INTO kit_idempotency(scope, key, body_hash, status, headers, body, at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![scope, key, hash, kept.status, kept.headers, kept.body, now()],
        )?;
        Ok(())
    })
    .await
}

/// The kept answer as a response again.
fn rebuild(kept: Kept) -> Result<Response, StoreError> {
    let headers: Vec<(String, String)> = serde_json::from_str(&kept.headers).map_err(damaged)?;
    let status = u16::try_from(kept.status).unwrap_or(0);
    headers
        .iter()
        .fold(
            Response::builder().status(status),
            |builder, (name, value)| builder.header(name.as_str(), value.as_str()),
        )
        .body(Body::from(kept.body))
        .map_err(damaged)
}

/// The locks of the keys that are in use. A key that is in use by one request makes the same key of
/// another wait, so a double click runs once.
static LOCKS: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Mutex::default);

struct Held {
    id: String,
    lock: Option<Arc<tokio::sync::Mutex<()>>>,
    guard: Option<OwnedMutexGuard<()>>,
}

fn locks() -> std::sync::MutexGuard<'static, HashMap<String, Arc<tokio::sync::Mutex<()>>>> {
    LOCKS
        .lock()
        .expect("the names of the locks are never left half written")
}

impl Held {
    async fn acquire(scope: &str, key: &str) -> Self {
        let id = format!("{scope}\n{key}");
        let lock = Arc::clone(locks().entry(id.clone()).or_default());
        let mut held = Self {
            id,
            lock: Some(Arc::clone(&lock)),
            guard: None,
        };
        held.guard = Some(lock.lock_owned().await);
        held
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.guard.take();
        self.lock.take();
        let mut all = locks();
        if all
            .get(&self.id)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            all.remove(&self.id);
        }
    }
}

/// Run `run` once for the key; the same key with the same body answers what the first run
/// answered.
///
/// The answer of a run is kept for 24 hours when it is a success; a failure is not kept, so the
/// same key may try again. The same key with another `body_hash` answers 422
/// `idempotency.mismatch` and runs nothing. `scope` is made with [`scope()`]; the table
/// `kit_idempotency` is created when it is missing.
///
/// A store that cannot be read answers its failure before `run` starts. A store that cannot be
/// written after `run` gives the answer of `run` all the same, because the work is done.
pub async fn once(
    pool: &Pool,
    scope: &str,
    key: &str,
    body_hash: [u8; 32],
    run: impl AsyncFnOnce() -> Response,
) -> Response {
    match begin(pool, scope, key, body_hash).await {
        Start::Answer(response) => response,
        Start::Run(held) => {
            let response = run().await;
            finish(pool, scope, key, body_hash, response, held).await
        }
    }
}

/// What the table says about a key.
enum Start {
    /// The answer is known: kept, refused or failed.
    Answer(Response),
    /// Nothing is kept; the caller runs while it holds the key.
    Run(Held),
}

async fn begin(pool: &Pool, scope: &str, key: &str, body_hash: [u8; 32]) -> Start {
    let held = Held::acquire(scope, key).await;
    match lookup(pool, scope, key).await {
        Err(error) => Start::Answer(Problem::from(error).into_response()),
        Ok(None) => Start::Run(held),
        Ok(Some(kept)) if kept.body_hash == body_hash => Start::Answer(
            rebuild(kept).unwrap_or_else(|error| Problem::from(error).into_response()),
        ),
        Ok(Some(_)) => Start::Answer(
            Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "idempotency.mismatch").into_response(),
        ),
    }
}

/// Keep the answer of a run that succeeded and give it back; the key is free again afterwards.
async fn finish(
    pool: &Pool,
    scope: &str,
    key: &str,
    body_hash: [u8; 32],
    response: Response,
    _held: Held,
) -> Response {
    if !response.status().is_success() {
        return response;
    }
    let (parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, usize::MAX).await else {
        return Problem::new(StatusCode::INTERNAL_SERVER_ERROR, "internal.failed").into_response();
    };
    let pairs: Vec<(&str, String)> = parts
        .headers
        .iter()
        .map(|(name, value)| {
            (
                name.as_str(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    let kept = Kept {
        body_hash: body_hash.to_vec(),
        status: i64::from(parts.status.as_u16()),
        headers: json!(pairs).to_string(),
        body: bytes.to_vec(),
    };
    keep(pool, scope, key, body_hash, kept).await.ok();
    Response::from_parts(parts, Body::from(bytes))
}
