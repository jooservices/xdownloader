use std::fs;
use std::io;
use std::path::Path;
use std::thread::sleep;
use std::time::{Duration, Instant};

use xd_core::control::Failure;
use xd_core::files::{OnExisting, Place};

use crate::trash::{Disk, move_to_bin};
use crate::{DiskFiles, io_failure, os};

/// How long a rename keeps trying while another program holds the file.
const WAIT: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_millis(100);

pub(super) fn publish(
    files: &DiskFiles,
    from: &Place,
    to: &Place,
    rule: OnExisting,
) -> Result<Place, Failure> {
    let source = files.real_path(from)?;
    let mut target = to.clone();
    let mut destination = files.real_path(to)?;
    if destination.exists() {
        match rule {
            OnExisting::Ask => return Err(Failure::new("file.exists")),
            OnExisting::Skip => return Ok(target),
            OnExisting::Rename => {
                (target, destination) = next_free(files, to)?;
            }
            OnExisting::Replace => recycle(&destination)?,
        }
    }
    rename_within(&source, &destination, WAIT, os::is_in_use)?;
    Ok(target)
}

/// Moves a file to the recycle bin of the system.
pub(super) fn recycle(path: &Path) -> Result<(), Failure> {
    move_to_bin(&Disk::of(path), path).map(|_| ())
}

fn next_free(files: &DiskFiles, to: &Place) -> Result<(Place, std::path::PathBuf), Failure> {
    let mut index = 2_u64;
    loop {
        let place = Place {
            root: to.root.clone(),
            path: numbered(&to.path, index),
        };
        let path = files.real_path(&place)?;
        if !path.exists() {
            return Ok((place, path));
        }
        index += 1;
    }
}

/// `dir/name.ext` becomes `dir/name (2).ext`; a name without extension gets the number at its end.
fn numbered(path: &str, index: u64) -> String {
    let (folder, name) = path.split_at(path.rfind('/').map_or(0, |at| at + 1));
    let (stem, extension) = match name.rfind('.') {
        Some(at) if at > 0 => name.split_at(at),
        _ => (name, ""),
    };
    format!("{folder}{stem} ({index}){extension}")
}

/// Renames in one step; while `busy` says another program holds the file it tries again until `limit` has passed.
fn rename_within(
    from: &Path,
    to: &Path,
    limit: Duration,
    busy: fn(&io::Error) -> bool,
) -> Result<(), Failure> {
    let deadline = Instant::now() + limit;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(error) if !busy(&error) => return Err(io_failure(error)),
            Err(_) if Instant::now() >= deadline => return Err(Failure::new("file.in_use")),
            Err(_) => sleep(PAUSE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_names_before_the_extension() {
        assert_eq!(numbered("a.bin", 2), "a (2).bin");
        assert_eq!(numbered("sub/dir/a.tar.gz", 3), "sub/dir/a.tar (3).gz");
        assert_eq!(numbered("noext", 2), "noext (2)");
        assert_eq!(numbered(".hidden", 2), ".hidden (2)");
        assert_eq!(numbered("sub.d/noext", 2), "sub.d/noext (2)");
    }

    #[test]
    fn a_held_file_ends_as_in_use_after_the_limit() {
        let missing = Path::new("xd-files-missing-source");
        let target = Path::new("xd-files-missing-target");
        let failure = rename_within(missing, target, Duration::from_millis(50), |_| true)
            .expect_err("held file");
        assert_eq!(failure.code, "file.in_use");
    }

    #[test]
    fn another_error_is_translated_at_once() {
        let missing = Path::new("xd-files-missing-source");
        let target = Path::new("xd-files-missing-target");
        let failure = rename_within(missing, target, WAIT, |_| false).expect_err("missing");
        assert_eq!(failure.code, "disk.folder_missing");
    }
}
