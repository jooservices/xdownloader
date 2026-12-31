//! What a download does to its file on the disk: the removal asked for, and the move of a
//! finished file to another folder or name.

use tokio::sync::watch;
use xd_core::control::{ControlError, Snapshot, State, Stop, Target};
use xd_core::files::{Files, Place, Removal};
use xd_feature_library::move_file;
use xd_platform_files::DiskFiles;

use crate::http::DEFAULT_ROOT;
use crate::transfer::{final_place, partial_place};

fn denied(code: &str) -> ControlError {
    ControlError::Denied { code: code.into() }
}

/// The place of a file of this download with an allowed folder in it.
fn rooted(place: Place) -> Place {
    if place.root.is_empty() {
        Place {
            root: DEFAULT_ROOT.to_owned(),
            ..place
        }
    } else {
        place
    }
}

/// Removes the file of a download: the finished one, or the unfinished one beside it. A file that
/// is not there any more is what the user wanted.
///
/// # Errors
/// `Denied` with the code of the files, for example `trash.unavailable`.
pub(crate) async fn drop_files(
    files: &DiskFiles,
    now: &Snapshot,
    how: Removal,
) -> Result<(), ControlError> {
    let place = rooted(if now.state == State::Completed {
        final_place(now)
    } else {
        partial_place(now)
    });
    match files.real_path(&place) {
        // A folder or a file that is not there any more is what the user wanted.
        Err(failure) if failure.code == "disk.folder_missing" => return Ok(()),
        Err(failure) => return Err(denied(&failure.code)),
        Ok(path) if std::fs::symlink_metadata(&path).is_err() => return Ok(()),
        Ok(_) => {}
    }
    files
        .remove(&place, how)
        .await
        .map_err(|failure| denied(&failure.code))
}

/// What a finished file needs to go back.
pub(crate) struct Moved {
    /// The target as it is stored now.
    pub target: Target,
    /// The name as it is shown now.
    pub name: String,
    from: Place,
    to: Place,
}

/// Moves the finished file of `now` to `wish`; an empty root keeps the folder root, a missing name
/// keeps the name. The folder is made when it is missing.
///
/// # Errors
/// `Denied` with `file.exists` for a taken name, `file.move_failed` for a copy that did not end,
/// or the code of the files.
pub(crate) async fn relocate(
    files: &DiskFiles,
    now: &Snapshot,
    wish: &Target,
) -> Result<Moved, ControlError> {
    let mut next = now.clone();
    if !wish.root.is_empty() {
        wish.root.clone_into(&mut next.target.root);
    }
    next.target.folder.clone_from(&wish.folder);
    if let Some(name) = &wish.name {
        next.target.name = Some(name.clone());
        next.name.clone_from(name);
    }
    let (from, to) = (rooted(final_place(now)), rooted(final_place(&next)));
    let root = if next.target.root.is_empty() {
        DEFAULT_ROOT
    } else {
        &next.target.root
    };
    files
        .make_folder(root, next.target.folder.trim_matches('/'))
        .map_err(|failure| denied(&failure.code))?;
    // The sender stays alive for the whole move, so the move is never told to stop.
    let (_alive, stop) = watch::channel(false);
    let placed = move_file(files, &from, &to, Stop(stop))
        .await
        .map_err(|failure| denied(&failure.code))?;
    Ok(Moved {
        target: next.target,
        name: next.name,
        from,
        to: placed,
    })
}

/// Puts a moved file back, when the store could not keep the new place.
pub(crate) async fn undo(files: &DiskFiles, moved: &Moved) {
    let (_alive, stop) = watch::channel(false);
    let _ = move_file(files, &moved.to, &moved.from, Stop(stop)).await;
}
