//! Puts a removed download back.
//!
//! The file goes to the recycle bin, and the row can be written again. Tags, note and page are
//! not part of this record; this path does not delete them.

use std::path::PathBuf;

use xd_core::control::{Event, Failure, Snapshot};
use xd_core::resume::Mark;
use xd_platform_files::{Disk, move_to_bin, purge, put_back};
use xd_test_kit::store_suite::{DownloadStore, StoreError};

/// A download that was taken out and can be put back.
pub struct Removed {
    /// The row as it was.
    pub snapshot: Snapshot,
    /// Resume mark, when the file was unfinished.
    pub mark: Option<Mark>,
    /// Files that were moved to the recycle bin.
    pub trashed: Vec<TrashedFile>,
}

/// One file in the recycle bin.
#[derive(Clone, Debug)]
pub struct TrashedFile {
    /// Where it was.
    pub from: PathBuf,
    /// Id the recycle bin gave it.
    pub id: String,
}

/// Puts the files back, then writes the row and a changed event.
///
/// # Errors
/// A code of the file system when a file cannot be restored, or a code of the store when the row
/// cannot be written. A store error leaves the files already restored.
pub async fn restore(removed: Removed, store: &dyn DownloadStore) -> Result<(), Failure> {
    for file in &removed.trashed {
        put_back(&file.from, &file.id)?;
    }
    let event = Event::Changed {
        id: removed.snapshot.id.clone(),
        revision: removed.snapshot.revision,
    };
    store
        .save(&removed.snapshot, removed.mark.as_ref(), Some(&event))
        .await
        .map_err(store_failure)
}

/// `trash` moves every file to the recycle bin. `delete` removes every file for good.
///
/// A disk that has no bin answers `trash.unavailable` and leaves the files where they are.
///
/// # Errors
/// `link.invalid` for another word, `disk.denied` when a path is not a file, `trash.unavailable`
/// when the bin cannot take the files, or a code of the system.
pub fn remove_files(
    disk: &Disk,
    paths: &[PathBuf],
    files: &str,
) -> Result<Vec<TrashedFile>, Failure> {
    match files {
        "trash" => trash_each(disk, paths),
        "delete" => delete_each(paths),
        _ => Err(Failure::new("link.invalid")),
    }
}

fn delete_each(paths: &[PathBuf]) -> Result<Vec<TrashedFile>, Failure> {
    for path in paths {
        purge(path)?;
    }
    Ok(Vec::new())
}

fn trash_each(disk: &Disk, paths: &[PathBuf]) -> Result<Vec<TrashedFile>, Failure> {
    if paths.iter().any(|path| !path.is_file()) {
        return Err(Failure::new("disk.denied"));
    }
    if !disk.accepts() {
        return Err(Failure::new("trash.unavailable"));
    }
    let mut trashed = Vec::new();
    for path in paths {
        trashed.push(TrashedFile {
            from: path.clone(),
            id: move_to_bin(disk, path)?,
        });
    }
    Ok(trashed)
}

fn store_failure(error: StoreError) -> Failure {
    match error {
        StoreError::Full => Failure::new("disk.full").with("missing_bytes", 1),
        StoreError::Busy => Failure::new("store.busy"),
        StoreError::Damaged(_) => Failure::new("store.damaged"),
        StoreError::Newer { .. } => Failure::new("store.newer"),
        StoreError::Sql(_) => Failure::new("store.failed"),
    }
}
