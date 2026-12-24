//! Free and total bytes of the disk that holds a folder.

use std::io;
use std::path::Path;

/// Free and total bytes of the disk that holds `path`.
///
/// # Errors
/// The error of the system, a folder that does not exist is `NotFound` on every system.
pub fn space(path: &Path) -> io::Result<(u64, u64)> {
    if !path.is_dir() {
        return Err(io::Error::from(io::ErrorKind::NotFound));
    }
    fs4::available_space(path).and_then(|free| fs4::total_space(path).map(|total| (free, total)))
}
