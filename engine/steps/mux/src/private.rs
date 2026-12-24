//! Private data in what ffmpeg prints.
//!
//! ffmpeg names the files it works on, and a link it opens may hold a token. Both are hidden
//! before a line goes to the log of a download.
use std::cmp::Reverse;
use std::path::Path;
use xd_tool_kit::hide;

/// What stands in the place of a name: only the ending stays, as in a hidden link.
fn mask(path: &Path) -> String {
    let ending = path.extension().map_or_else(String::new, |ending| {
        format!(".{}", ending.to_string_lossy())
    });
    format!("…{ending}")
}

/// The whole path and the file name of one file, each with its mask.
fn needles(path: &Path) -> Vec<(String, String)> {
    let mask = mask(path);
    [Some(path.as_os_str()), path.file_name()]
        .into_iter()
        .flatten()
        .map(|needle| (needle.to_string_lossy().into_owned(), mask.clone()))
        .collect()
}

/// One line of ffmpeg, safe for the log: links, tokens and cookies are hidden by tool-kit, and the
/// paths and the names of the files of the call are replaced. The long ones go first, so a name
/// that holds a shorter name is hidden as a whole.
pub(crate) fn line(text: &str, files: &[&Path]) -> String {
    let mut needles: Vec<(String, String)> = files.iter().flat_map(|file| needles(file)).collect();
    needles.sort_by_key(|(needle, _)| Reverse(needle.len()));
    needles
        .iter()
        .fold(hide::text(text), |text, (needle, mask)| {
            text.replace(needle, mask)
        })
}
