//! What goes into the file besides picture and sound: title, chapters, cover, parts left out.
use crate::cut::{kept_time, merge};
use std::fmt::Write;
use std::ops::Range;
use std::path::PathBuf;

/// A chapter, in seconds of the original video.
#[derive(Clone, Debug, PartialEq)]
pub struct Chapter {
    /// The title the player shows.
    pub title: String,
    /// Where it starts.
    pub from: f64,
    /// Where it ends.
    pub to: f64,
}

/// What a video site knows besides the video.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoExtras {
    /// The picture of the cover, a file of the disk.
    pub cover: Option<PathBuf>,
    /// The title of the video.
    pub title: Option<String>,
    /// The chapters.
    pub chapters: Vec<Chapter>,
    /// Parts to cut out (SponsorBlock), in seconds of the original video.
    pub skip: Vec<Range<f64>>,
}

/// A value of the file: `=`, `;`, `#` and `\` need a backslash, and so does a line break.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars().filter(|letter| *letter != '\r') {
        if matches!(letter, '=' | ';' | '#' | '\\' | '\n') {
            out.push('\\');
        }
        out.push(letter);
    }
    out
}

fn milliseconds(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

/// The text of the file for `-i` with `-map_metadata` and `-map_chapters` (FFMETADATA1).
///
/// The times of the chapters are those of the result: what is in `skip` is not in the video any
/// more, so the chapters after it come sooner. A chapter that lies only in a skipped part is left
/// out. Pure: the same extras give the same text.
pub fn metadata_file(extras: &VideoExtras) -> String {
    let removed = merge(&extras.skip);
    let mut text = String::from(";FFMETADATA1\n");
    if let Some(title) = &extras.title {
        let _ = writeln!(text, "title={}", escape(title));
    }
    for chapter in &extras.chapters {
        let start = milliseconds(kept_time(&removed, chapter.from));
        let end = milliseconds(kept_time(&removed, chapter.to));
        if end > start {
            let _ = write!(
                text,
                "[CHAPTER]\nTIMEBASE=1/1000\nSTART={start}\nEND={end}\ntitle={}\n",
                escape(&chapter.title)
            );
        }
    }
    text
}
