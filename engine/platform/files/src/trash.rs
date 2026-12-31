//! The recycle bin. A disk without one answers `trash.unavailable` and the file stays.

use std::fs;
use std::path::Path;

use xd_core::control::Failure;

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod listed;
#[cfg(target_os = "macos")]
mod mac;
mod volume;

#[cfg(any(target_os = "linux", target_os = "windows"))]
use listed as bin;
#[cfg(target_os = "macos")]
use mac as bin;

/// Whether the recycle bin of one disk can take a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disk {
    ready: bool,
}

impl Disk {
    /// What the operating system reports for the disk that holds `path`.
    #[must_use]
    pub fn of(path: &Path) -> Self {
        Self {
            ready: volume::ready(path),
        }
    }

    /// A disk that has a recycle bin.
    #[must_use]
    pub const fn ready() -> Self {
        Self { ready: true }
    }

    /// A disk that has no recycle bin.
    #[must_use]
    pub const fn unavailable() -> Self {
        Self { ready: false }
    }

    /// The bin can take a file.
    #[must_use]
    pub const fn accepts(self) -> bool {
        self.ready
    }
}

/// Moves `path` into the recycle bin and returns the id [`put_back`] needs.
///
/// A path that is not a file is `disk.denied`. A disk that cannot take it is
/// `trash.unavailable` and the file stays where it is.
///
/// # Errors
/// `disk.denied`, `trash.unavailable`, `disk.failed` or another code of the system.
pub fn move_to_bin(disk: &Disk, path: &Path) -> Result<String, Failure> {
    if !path.is_file() {
        return Err(Failure::new("disk.denied"));
    }
    if !disk.accepts() {
        return Err(Failure::new("trash.unavailable"));
    }
    bin::commit(path)
}

/// Puts the trashed file `id` back at `from`.
///
/// # Errors
/// `disk.folder_missing` when the id is not in the bin, `file.exists` when the old place is taken,
/// or a code of the system.
pub fn put_back(from: &Path, id: &str) -> Result<(), Failure> {
    bin::put_back(from, id)
}

/// Deletes `path` for good.
///
/// # Errors
/// The code of the system, for example `disk.folder_missing` when the file is already gone.
pub fn purge(path: &Path) -> Result<(), Failure> {
    fs::remove_file(path).map_err(super::io_failure)
}

pub(super) fn failure_of(error: &trash::Error) -> Failure {
    if bin_missing(error) {
        return Failure::new("trash.unavailable");
    }
    match error {
        trash::Error::CouldNotAccess { .. } | trash::Error::CanonicalizePath { .. } => {
            Failure::new("disk.denied")
        }
        trash::Error::RestoreCollision { .. } => Failure::new("file.exists"),
        #[cfg(all(
            unix,
            not(target_os = "macos"),
            not(target_os = "ios"),
            not(target_os = "android")
        ))]
        trash::Error::FileSystem { source, .. } => {
            super::io_failure(std::io::Error::new(source.kind(), "recycle"))
        }
        _ => Failure::new("disk.failed"),
    }
}

fn bin_missing(error: &trash::Error) -> bool {
    let text = error.to_string().to_lowercase();
    text.contains("recycle bin") && (text.contains("unavailable") || text.contains("not available"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn os_error(description: &str) -> trash::Error {
        trash::Error::Os {
            code: 1,
            description: description.into(),
        }
    }

    #[test]
    fn a_missing_bin_is_trash_unavailable_and_other_errors_keep_their_code() {
        let unavailable = failure_of(&os_error(
            "the Recycle Bin could not be found or is unavailable",
        ));
        assert_eq!(unavailable.code, "trash.unavailable");
        let drive = failure_of(&os_error("the Recycle Bin is not available on this drive"));
        assert_eq!(drive.code, "trash.unavailable");
        let full = failure_of(&os_error("the Recycle Bin is full"));
        assert_eq!(full.code, "disk.failed");
        let denied = failure_of(&trash::Error::CouldNotAccess {
            target: "a.bin".into(),
        });
        assert_eq!(denied.code, "disk.denied");
        let missing = failure_of(&trash::Error::CanonicalizePath {
            original: Path::new("gone").into(),
        });
        assert_eq!(missing.code, "disk.denied");
        let collision = failure_of(&trash::Error::RestoreCollision {
            path: Path::new("a.bin").into(),
            remaining_items: Vec::new(),
        });
        assert_eq!(collision.code, "file.exists");
        let other = failure_of(&trash::Error::TargetedRoot);
        assert_eq!(other.code, "disk.failed");
    }

    #[cfg(all(
        unix,
        not(target_os = "macos"),
        not(target_os = "ios"),
        not(target_os = "android")
    ))]
    #[test]
    fn a_file_system_error_uses_the_code_of_the_system() {
        let error = trash::Error::FileSystem {
            path: Path::new("a.bin").into(),
            source: std::io::Error::from(std::io::ErrorKind::NotFound),
        };
        assert_eq!(failure_of(&error).code, "disk.folder_missing");
    }

    #[test]
    fn a_path_that_is_not_a_file_is_refused_before_the_bin() {
        let missing = std::env::temp_dir().join(format!("xd-trash-missing-{}", std::process::id()));
        let error = move_to_bin(&Disk::ready(), &missing).expect_err("missing");
        assert_eq!(error.code, "disk.denied");
        let kept = std::env::temp_dir().join(format!("xd-trash-kept-{}", std::process::id()));
        fs::write(&kept, b"same").expect("file");
        assert!(Disk::of(&kept).accepts());
        assert!(Disk::ready().accepts());
        assert!(!Disk::unavailable().accepts());
        let refused = move_to_bin(&Disk::unavailable(), &kept).expect_err("no bin");
        assert_eq!(refused.code, "trash.unavailable");
        assert_eq!(fs::read(&kept).expect("stays"), b"same");
        let id = move_to_bin(&Disk::of(&kept), &kept).expect("trash");
        assert!(!kept.exists());
        put_back(&kept, &id).expect("back");
        assert_eq!(fs::read(&kept).expect("bytes"), b"same");
        let _ = fs::remove_file(&kept);
    }

    #[test]
    fn purge_removes_a_file_and_reports_one_that_is_gone() {
        let path = std::env::temp_dir().join(format!("xd-trash-purge-{}", std::process::id()));
        fs::write(&path, b"x").expect("file");
        purge(&path).expect("delete");
        assert!(!path.exists());
        assert_eq!(purge(&path).expect_err("gone").code, "disk.folder_missing");
    }
}
