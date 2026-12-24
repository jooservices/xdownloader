//! An engine whose database cannot be used: it serves `/health` and `/backups` until a copy is put
//! back or the engine is stopped.
use std::path::Path;
use std::sync::Arc;

use tokio::select;
use xd_core::control::Stop;
use xd_store_kit::{Pool, StoreError};

use crate::http::{self, Backups};
use crate::{EngineFile, Log, StartError};

/// The folder of the copies in the home folder.
pub(crate) fn folder(home: &Path) -> std::path::PathBuf {
    home.join("backups")
}

/// The database, opened and checked.
async fn open_checked(path: &Path) -> Result<Pool, StoreError> {
    let pool = xd_store_kit::open(path).await?;
    xd_store_kit::prepare(&pool).await?;
    xd_store_kit::verify(&pool).await?;
    Ok(pool)
}

/// The database of the home folder. A damaged one is served as `engine.not_ready` until a copy is
/// put back; `None` when the engine was stopped meanwhile.
pub(crate) async fn store(
    home: &Path,
    first_port: u16,
    listen: Option<http::Listen>,
    log: &Log,
    stop: &Stop,
) -> Result<Option<Pool>, StartError> {
    loop {
        match open_checked(&home.join("engine.db")).await {
            Ok(pool) => return Ok(Some(pool)),
            Err(StoreError::Damaged(_)) => {
                if !wait_for_copy(home, first_port, listen, log, stop.clone()).await? {
                    return Ok(None);
                }
            }
            Err(error) => return Err(StartError::Store(error)),
        }
    }
}

/// Serves until a copy was put back (`true`) or the engine is stopped (`false`).
async fn wait_for_copy(
    home: &Path,
    first_port: u16,
    listen: Option<http::Listen>,
    log: &Log,
    stop: Stop,
) -> Result<bool, StartError> {
    let key = http::write_key(home).map_err(StartError::Key)?;
    let backups = Arc::new(Backups::damaged(home.join("engine.db"), folder(home)));
    let (listener, port) = http::bind(first_port, listen).await?;
    let router = http::protect(
        http::damaged_router(&backups),
        crate::access_for(key, port, listen),
    );
    let engine = EngineFile::new(port);
    engine.write(home).map_err(StartError::Key)?;
    log.write("warn", "database damaged", &[("port", &port.to_string())]);
    let (mut ending, waiting) = (stop.clone(), backups.clone());
    let served = axum::serve(listener, router).with_graceful_shutdown(async move {
        select! {
            () = ending.wait() => {},
            () = waiting.restored() => {},
        }
    });
    // Serving ends only when the signal fires: the accept loop of axum never returns an error.
    let _ = served.await;
    EngineFile::remove(home);
    Ok(!*stop.0.borrow())
}
