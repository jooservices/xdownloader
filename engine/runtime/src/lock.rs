//! One engine per home folder: a lock of the system on `engine.lock`.
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

use xd_store_kit::StoreError;

use crate::{EngineFile, StartError};

/// The lock. The system frees it when the process ends, also when it is killed.
#[derive(Debug)]
pub struct LockFile {
    _file: File,
}

fn failed(error: &io::Error) -> StartError {
    StartError::Store(StoreError::Sql(format!("home folder: {error}")))
}

/// Takes the lock of the home folder and creates the folder when it is missing.
///
/// # Errors
/// [`StartError::AlreadyRunning`] when another engine holds the lock; its port is 0 while that
/// engine has not yet written `engine.json`.
pub fn acquire(home: &Path) -> Result<LockFile, StartError> {
    std::fs::create_dir_all(home).map_err(|e| failed(&e))?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join("engine.lock"))
        .map_err(|e| failed(&e))?;
    match file.try_lock() {
        Ok(()) => Ok(LockFile { _file: file }),
        Err(TryLockError::WouldBlock) => Err(StartError::AlreadyRunning {
            port: EngineFile::read(home).map_or(0, |engine| engine.port),
        }),
        Err(TryLockError::Error(e)) => Err(failed(&e)),
    }
}
