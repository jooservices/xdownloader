//! SQLite storage and migrations.
//!
//! One file holds the tables of every module. [`open`] returns a [`Pool`] with one writer and four
//! readers; [`migrate`] brings the tables of one module to its newest form.
//!
//! The outbox ([`append`], [`listen`]) keeps events in the same transaction as the change they
//! report. The runtime must call [`prepare`] once when the engine starts: it creates the tables
//! and deletes events older than 30 days. Before that, [`append`] and [`listen`] fail with
//! `store.failed`.
//!
//! The migration module name `kit` (tables `kit_*`) is reserved for this crate.

mod backup;
mod migrate;
mod outbox;
mod upgrade;

use std::cell::Cell;
use std::fmt;
use std::ops::Deref;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use tokio::sync::watch;

use rusqlite::{Connection, ErrorCode, OpenFlags, Transaction, TransactionBehavior};

pub use backup::{
    Saved, copy, find, io_error, list, restore, restore_file, snapshot, verify, verify_file,
};
pub use migrate::{Migration, migrate};
pub use outbox::{StoredEvent, append, listen, prepare, stored_events};
pub use upgrade::{Opened, open_checked};

const READERS: usize = 4;
const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

/// What can go wrong with the store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    /// The disk is full (`disk.full`).
    Full,
    /// Another writer holds the file for too long (`store.busy`).
    Busy,
    /// The file is not a usable database (`store.damaged`).
    Damaged(String),
    /// The file was written by a newer version (`store.newer`).
    Newer { found: u32, supported: u32 },
    /// The database upgrade failed and its verified backup was restored (`store.upgrade_failed`).
    UpgradeFailed(String),
    /// Any other failure (`store.failed`).
    Sql(String),
}

impl StoreError {
    /// The code of the error, as written in the error catalogue.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Full => "disk.full",
            Self::Busy => "store.busy",
            Self::Damaged(_) => "store.damaged",
            Self::Newer { .. } => "store.newer",
            Self::UpgradeFailed(_) => "store.upgrade_failed",
            Self::Sql(_) => "store.failed",
        }
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Damaged(text) | Self::Sql(text) | Self::UpgradeFailed(text) => {
                write!(f, "{}: {text}", self.code())
            }
            Self::Newer { found, supported } => {
                write!(f, "{}: found {found}, supported {supported}", self.code())
            }
            Self::Full | Self::Busy => f.write_str(self.code()),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        let text = error.to_string();
        match error.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => Self::Full,
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Self::Busy,
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => Self::Damaged(text),
            _ => Self::Sql(text),
        }
    }
}

/// The write transaction of [`Pool::write`]; rolled back when it is dropped without commit.
pub struct Tx<'a> {
    inner: Transaction<'a>,
    appended: Cell<bool>,
}

impl Deref for Tx<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        &self.inner
    }
}

/// One writer connection and four readers on the same file.
#[derive(Clone)]
pub struct Pool {
    writer: Arc<Mutex<Connection>>,
    readers: Arc<Vec<Mutex<Connection>>>,
    next: Arc<AtomicUsize>,
    wake: Arc<watch::Sender<u64>>,
}

/// Wake the listeners of the outbox after a commit that appended an event.
fn notify(wake: &watch::Sender<u64>, appended: bool) {
    if appended {
        wake.send_modify(|count| *count += 1);
    }
}

fn lock(connection: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    // A panic in an earlier closure poisons the lock; the connection itself is still sound,
    // because an unfinished transaction is rolled back while the panic unwinds.
    connection
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

async fn blocking<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, StoreError> + Send + 'static,
) -> Result<T, StoreError> {
    tokio::task::spawn_blocking(job)
        .await
        .map_err(|e| StoreError::Sql(e.to_string()))?
}

impl Pool {
    /// Run `f` in a write transaction: committed when it returns `Ok`, rolled back otherwise.
    ///
    /// # Errors
    /// The error of `f`, or of beginning or committing the transaction.
    pub async fn write<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Tx<'_>) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let writer = Arc::clone(&self.writer);
        let wake = Arc::clone(&self.wake);
        blocking(move || {
            let mut connection = lock(&writer);
            let inner = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let tx = Tx {
                inner,
                appended: Cell::new(false),
            };
            let value = f(&tx)?;
            tx.inner.commit()?;
            notify(&wake, tx.appended.get());
            Ok(value)
        })
        .await
    }

    /// Run `f` on the writer connection, outside a transaction.
    pub(crate) async fn exclusive<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let writer = Arc::clone(&self.writer);
        blocking(move || f(&mut lock(&writer))).await
    }

    /// Run `f` on one of the reader connections.
    ///
    /// # Errors
    /// The error of `f`.
    pub async fn read<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, StoreError> + Send + 'static,
    ) -> Result<T, StoreError> {
        let index = self.next.fetch_add(1, Ordering::Relaxed) % READERS;
        let readers = Arc::clone(&self.readers);
        blocking(move || f(&lock(&readers[index]))).await
    }
}

fn open_connections(
    path: &Path,
    reader: impl Fn(&Path) -> Result<Connection, StoreError>,
) -> Result<Pool, StoreError> {
    let writer = Connection::open(path)?;
    writer.busy_timeout(BUSY_TIMEOUT)?;
    writer.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
    )?;
    let readers = (0..READERS)
        .map(|_| reader(path).map(Mutex::new))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Pool {
        writer: Arc::new(Mutex::new(writer)),
        readers: Arc::new(readers),
        next: Arc::new(AtomicUsize::new(0)),
        wake: Arc::new(watch::channel(0).0),
    })
}

fn open_reader(path: &Path) -> Result<Connection, StoreError> {
    let reader = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    reader.busy_timeout(BUSY_TIMEOUT)?;
    reader.execute_batch("PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")?;
    Ok(reader)
}

/// Open (and create when missing) the database file with the settings of [`Pool`].
///
/// # Errors
/// [`StoreError::Damaged`] when the file is not a database, [`StoreError::Sql`] when it cannot be
/// opened.
pub async fn open(path: &Path) -> Result<Pool, StoreError> {
    let path = path.to_path_buf();
    blocking(move || open_connections(&path, open_reader)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failure(code: ErrorCode) -> StoreError {
        let ffi = rusqlite::ffi::Error {
            code,
            extended_code: std::num::NonZero::<i32>::MIN,
        };
        StoreError::from(rusqlite::Error::SqliteFailure(ffi, None))
    }

    #[test]
    fn sqlite_codes_map_to_store_errors() {
        let all = [
            (ErrorCode::DiskFull, "disk.full"),
            (ErrorCode::DatabaseBusy, "store.busy"),
            (ErrorCode::DatabaseLocked, "store.busy"),
            (ErrorCode::DatabaseCorrupt, "store.damaged"),
            (ErrorCode::NotADatabase, "store.damaged"),
            (ErrorCode::ReadOnly, "store.failed"),
        ];
        for (code, expected) in all {
            assert_eq!(failure(code).code(), expected);
        }
        let other = StoreError::from(rusqlite::Error::QueryReturnedNoRows);
        assert_eq!(other.code(), "store.failed");
    }

    #[test]
    fn a_reader_that_cannot_open_fails_the_open() {
        let dir = std::env::temp_dir().join("xd-store-kit-reader-test");
        let path = dir.join("x.db");
        std::fs::create_dir_all(&dir).unwrap();
        let result = open_connections(&path, |_| Err(StoreError::Busy));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(result.err(), Some(StoreError::Busy));
    }

    #[test]
    fn codes_and_texts() {
        let all = [
            (StoreError::Full, "disk.full", "disk.full"),
            (StoreError::Busy, "store.busy", "store.busy"),
            (
                StoreError::Damaged("x".into()),
                "store.damaged",
                "store.damaged: x",
            ),
            (
                StoreError::Newer {
                    found: 3,
                    supported: 2,
                },
                "store.newer",
                "store.newer: found 3, supported 2",
            ),
            (
                StoreError::Sql("y".into()),
                "store.failed",
                "store.failed: y",
            ),
        ];
        for (error, code, text) in all {
            assert_eq!(error.code(), code);
            assert_eq!(error.to_string(), text);
        }
    }
}
