//! Moves a finished file to another place and never loses it on the way.
//!
//! On the same disk the file is renamed in one step. When the system says the target is another
//! disk, the file is copied to a temporary name beside the target, both copies are compared by
//! SHA-256, the copy gets its final name, and only then the old file goes. A stop, a failure or
//! a kill at any moment leaves the old file whole; a leftover temporary copy is swept at start.

use sha2::{Digest, Sha256};
use xd_core::control::{Failure, Stop};
use xd_core::files::{Files, OnExisting, Place, Removal};
use xd_platform_files::DiskFiles;

/// The end of the temporary copy beside the target.
pub const MOVE_SUFFIX: &str = ".xdl-move";

/// How much is read and written at once.
const CHUNK: u32 = 1024 * 1024;

/// Moves `from` to `to` and returns the place the file has now.
///
/// # Errors
/// `file.exists` when the target name is taken, the code of the files when a rename fails for
/// another reason than a second disk, and `file.move_failed` with the value `reason` when the copy
/// to another disk did not end: the old file is whole and no temporary copy is left.
pub async fn move_file(
    files: &dyn Files,
    from: &Place,
    to: &Place,
    stop: Stop,
) -> Result<Place, Failure> {
    if from == to {
        return Ok(to.clone());
    }
    match files.publish(from, to, OnExisting::Ask).await {
        Err(failure) if failure.code == "disk.failed" => copy_across(files, from, to, stop).await,
        done => done,
    }
}

/// Removes every temporary copy that a killed move left in the allowed folders; returns how many.
#[must_use]
pub fn sweep_moves(files: &DiskFiles) -> usize {
    files.sweep(MOVE_SUFFIX)
}

fn failed(reason: &str) -> Failure {
    Failure::new("file.move_failed").with("reason", reason)
}

fn failed_by(failure: &Failure) -> Failure {
    failed(&failure.code)
}

async fn copy_across(
    files: &dyn Files,
    from: &Place,
    to: &Place,
    mut stop: Stop,
) -> Result<Place, Failure> {
    if files.open(to).await.is_ok() {
        return Err(Failure::new("file.exists"));
    }
    let temp = Place {
        root: to.root.clone(),
        path: format!("{}{MOVE_SUFFIX}", to.path),
    };
    // A copy that an earlier kill left is not ours any more.
    let _ = files.remove(&temp, Removal::Delete).await;
    let outcome = copy_and_publish(files, from, &temp, to, &mut stop).await;
    if outcome.is_err() {
        let _ = files.remove(&temp, Removal::Delete).await;
    }
    outcome
}

async fn copy_and_publish(
    files: &dyn Files,
    from: &Place,
    temp: &Place,
    to: &Place,
    stop: &mut Stop,
) -> Result<Place, Failure> {
    let copied = copy_all(files, from, temp, stop).await?;
    if digest_of(files, temp).await? != copied {
        return Err(failed("checksum"));
    }
    let placed = files
        .publish(temp, to, OnExisting::Ask)
        .await
        .map_err(|failure| failed_by(&failure))?;
    if let Err(failure) = files.remove(from, Removal::Delete).await {
        // Two whole files are one too many: the old one stays and the new one goes.
        let _ = files.remove(&placed, Removal::Delete).await;
        return Err(failed_by(&failure));
    }
    Ok(placed)
}

/// Copies every byte and returns the SHA-256 of what was read. The handles are closed on return.
async fn copy_all(
    files: &dyn Files,
    from: &Place,
    temp: &Place,
    stop: &mut Stop,
) -> Result<[u8; 32], Failure> {
    let source = files
        .open(from)
        .await
        .map_err(|failure| failed_by(&failure))?;
    let target = files
        .create(temp, None)
        .await
        .map_err(|failure| failed_by(&failure))?;
    let mut hash = Sha256::new();
    let mut offset = 0_u64;
    loop {
        if *stop.0.borrow() {
            return Err(failed("stopped"));
        }
        let chunk = source
            .read_at(offset, CHUNK)
            .await
            .map_err(|failure| failed_by(&failure))?;
        if chunk.is_empty() {
            break;
        }
        hash.update(&chunk);
        offset += chunk.len() as u64;
        target
            .write_at(offset - chunk.len() as u64, chunk)
            .await
            .map_err(|failure| failed_by(&failure))?;
    }
    target.sync().await.map_err(|failure| failed_by(&failure))?;
    Ok(hash.finalize().into())
}

async fn digest_of(files: &dyn Files, at: &Place) -> Result<[u8; 32], Failure> {
    let handle = files
        .open(at)
        .await
        .map_err(|failure| failed_by(&failure))?;
    let mut hash = Sha256::new();
    let mut offset = 0_u64;
    loop {
        let chunk = handle
            .read_at(offset, CHUNK)
            .await
            .map_err(|failure| failed_by(&failure))?;
        if chunk.is_empty() {
            return Ok(hash.finalize().into());
        }
        hash.update(&chunk);
        offset += chunk.len() as u64;
    }
}
