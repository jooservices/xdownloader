//! Parts to leave out: the parts that stay, and the list that tells ffmpeg to join them.
//!
//! ffmpeg copies only whole pieces, so the pieces that stay are named in a list for its concat
//! reader, one list for each part. The lists are written next to the result and removed afterwards.
use std::ops::Range;
use std::path::{Path, PathBuf};
use xd_core::control::Failure;
use xd_core::step::StepError;

use crate::MuxOptions;

/// The parts to leave out, in seconds: sorted, without what is empty, negative or no finite number, and
/// without overlaps.
pub(crate) fn merge(skip: &[Range<f64>]) -> Vec<Range<f64>> {
    let mut sorted: Vec<Range<f64>> = skip
        .iter()
        .filter(|part| {
            part.start.is_finite()
                && part.end.is_finite()
                && part.end > part.start
                && part.end > 0.0
        })
        .map(|part| part.start.max(0.0)..part.end)
        .collect();
    sorted.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut merged: Vec<Range<f64>> = Vec::with_capacity(sorted.len());
    for part in sorted {
        match merged.last_mut() {
            Some(last) if part.start <= last.end => last.end = last.end.max(part.end),
            _ => merged.push(part),
        }
    }
    merged
}

/// Where a moment of the original is in the result: the time before it that was left out is gone.
pub(crate) fn kept_time(removed: &[Range<f64>], moment: f64) -> f64 {
    let gone: f64 = removed
        .iter()
        .map(|part| (moment.min(part.end) - part.start).max(0.0))
        .sum();
    moment - gone
}

/// The pieces that stay, as start and end in seconds; the last one has no end.
fn pieces(removed: &[Range<f64>]) -> Vec<(f64, Option<f64>)> {
    let mut pieces = Vec::with_capacity(removed.len() + 1);
    let mut from = 0.0;
    for part in removed {
        if part.start > from {
            pieces.push((from, Some(part.start)));
        }
        from = part.end;
    }
    pieces.push((from, None));
    pieces
}

/// A path for a list of ffmpeg: slashes on every system, and a quote is closed, written and opened.
fn quoted(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The list for the concat reader of ffmpeg: the pieces of `part` that stay.
pub(crate) fn concat_list(part: &Path, removed: &[Range<f64>]) -> String {
    let mut list = String::from("ffconcat version 1.0\n");
    for (from, to) in pieces(removed) {
        list.push_str(&format!("file {}\ninpoint {from}\n", quoted(part)));
        if let Some(to) = to {
            list.push_str(&format!("outpoint {to}\n"));
        }
    }
    list
}

/// The file of the list for one kind of part, next to the result.
pub(crate) fn list_path(out: &Path, kind: &str) -> PathBuf {
    let mut name = out.as_os_str().to_owned();
    name.push(format!(".{kind}.concat"));
    PathBuf::from(name)
}

/// The lists to write: for each part, the file and what is in it. None when nothing is left out.
pub(crate) fn lists(options: &MuxOptions, out: &Path) -> Vec<(PathBuf, String)> {
    let removed = merge(&options.remove);
    if removed.is_empty() {
        return Vec::new();
    }
    [("video", &options.video), ("audio", &options.audio)]
        .into_iter()
        .filter_map(|(kind, part)| {
            let part = part.as_deref()?;
            Some((list_path(out, kind), concat_list(part, &removed)))
        })
        .collect()
}

/// Writes the lists. Only a folder that is gone or a name that is taken can stop it.
pub(crate) async fn write(lists: &[(PathBuf, String)]) -> Result<(), StepError> {
    for (path, text) in lists {
        if tokio::fs::write(path, text).await.is_err() {
            return Err(StepError {
                failure: Failure::new("disk.failed"),
                retryable: false,
            });
        }
    }
    Ok(())
}

/// Removes the lists: they are made by the step and nobody else needs them.
pub(crate) async fn forget(lists: &[(PathBuf, String)]) {
    for (path, _) in lists {
        let _ = tokio::fs::remove_file(path).await;
    }
}
