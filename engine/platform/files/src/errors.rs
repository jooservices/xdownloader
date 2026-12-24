//! Translation of the errors of the system to stable codes.

use std::io::{self, ErrorKind};

use xd_core::control::Failure;

/// Translates a system error: `disk.full` with `missing_bytes`, `disk.folder_missing`,
/// `file.exists`, `disk.denied` or `disk.failed`. `folder` names the allowed folder (never a path).
pub fn classify(error: &io::Error, folder: &str, missing: Option<u64>) -> Failure {
    let failure = match error.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
            Failure::new("disk.full").with("missing_bytes", missing.unwrap_or(1).max(1))
        }
        ErrorKind::NotFound => Failure::new("disk.folder_missing"),
        ErrorKind::AlreadyExists => return Failure::new("file.exists"),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => Failure::new("disk.denied"),
        _ => Failure::new("disk.failed"),
    };
    if folder.is_empty() || failure.code == "disk.full" {
        failure
    } else {
        failure.with("folder", folder)
    }
}
