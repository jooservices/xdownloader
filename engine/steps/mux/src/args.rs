//! The arguments of ffmpeg: a pure function of the options and the output.
use crate::MuxOptions;
use crate::format::{Format, choose, is_mp3};
use std::ffi::OsString;
use std::path::Path;

/// ffmpeg never asks (`-nostdin`), prints no banner and no progress, only errors, and writes into
/// the file the step has reserved for the result (`-y`).
const FRAME: [&str; 6] = [
    "-nostdin",
    "-hide_banner",
    "-nostats",
    "-loglevel",
    "error",
    "-y",
];
/// A part is a file of the disk. A downloaded file that is a playlist cannot make ffmpeg open a
/// connection of its own: every connection goes through a lane.
const LOCAL: [&str; 2] = ["-protocol_whitelist", "file"];
/// Nothing is encoded again.
const COPY: [&str; 2] = ["-c", "copy"];
/// Sound that is not MP3 yet.
const MP3: [&str; 4] = ["-c:a", "libmp3lame", "-b:a", "192k"];

/// The streams to take: the first picture and all sound of the parts.
fn maps(options: &MuxOptions) -> &'static [&'static str] {
    match (options.video.is_some(), options.audio.is_some()) {
        (true, true) => &["0:v:0", "1:a"],
        (true, false) => &["0:v:0", "0:a?"],
        (false, true) => &["0:a:0"],
        (false, false) => &[],
    }
}

fn codecs(options: &MuxOptions, format: Format) -> &'static [&'static str] {
    if format == Format::Mp3 && !is_mp3(&options.codecs) {
        &MP3
    } else {
        &COPY
    }
}

/// The arguments for ffmpeg, without the program itself. Every path is one argument, whatever it holds.
/// ffmpeg may read the parts from the disk only.
///
/// Parts that fit the file type are copied: `-c copy`. Sound without a picture is made into MP3 with
/// libmp3lame at 192 kbit/s, unless it is MP3 already. The file type is named with `-f`, so the
/// ending of `out` does not matter. `cover`, `metadata`, `cut` and `remove` are filled by other
/// tickets and do not change the arguments yet.
pub fn arguments(options: &MuxOptions, out: &Path) -> Vec<OsString> {
    let format = choose(options).format;
    let mut args: Vec<OsString> = FRAME.iter().map(OsString::from).collect();
    for part in [&options.video, &options.audio].into_iter().flatten() {
        args.extend(LOCAL.iter().map(OsString::from));
        args.push("-i".into());
        args.push(part.into());
    }
    for map in maps(options) {
        args.push("-map".into());
        args.push(map.into());
    }
    args.extend(codecs(options, format).iter().map(OsString::from));
    args.push("-f".into());
    args.push(format.muxer().into());
    args.push(out.into());
    args
}
