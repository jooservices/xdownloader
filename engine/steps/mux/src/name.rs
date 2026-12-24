//! The name of the result: next to the part, and never a file that is there already.
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use tokio::fs::OpenOptions;
use xd_core::control::Failure;
use xd_core::step::StepError;

/// How many names are tried before the step gives up.
const TRIES: u32 = 1000;

fn candidate(part: &Path, number: u32, extension: &str) -> PathBuf {
    let mut name = part.file_stem().unwrap_or_default().to_owned();
    if number > 1 {
        name.push(format!(" ({number})"));
    }
    name.push(".");
    name.push(extension);
    part.with_file_name(name)
}

fn refused(code: &str) -> StepError {
    StepError {
        failure: Failure::new(code),
        retryable: false,
    }
}

/// Makes an empty file of the first free name: `name.ext` in the folder of `part`; when that is
/// taken `name (2).ext`, `name (3).ext` and so on, as a download does.
///
/// The file is created in the same step that tests the name, so two results never get one name
/// and a file of somebody else is never taken. It is ours: the step removes it when ffmpeg fails.
pub(crate) async fn reserve(part: &Path, extension: &str) -> Result<PathBuf, StepError> {
    for number in 1..=TRIES {
        let path = candidate(part, number, extension);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
        {
            Ok(_) => return Ok(path),
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Err(refused("disk.failed")),
        }
    }
    Err(refused("file.no_free_name"))
}
