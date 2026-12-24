//! The arguments of ffmpeg: a pure function of the options and the output.
use crate::MuxOptions;
use crate::cut::{list_path, merge};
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
/// The parts are read through the list of the pieces that stay.
const CONCAT: [&str; 4] = ["-f", "concat", "-safe", "0"];
/// A file of metadata.
const META: [&str; 2] = ["-f", "ffmetadata"];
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

fn codecs(options: &MuxOptions, format: Format) -> Vec<&'static str> {
    if format == Format::Mp3 && !is_mp3(&options.codecs) {
        let mut sound = MP3.to_vec();
        if options.cover.is_some() {
            sound.extend(["-c:v", "copy"]);
        }
        sound
    } else {
        COPY.to_vec()
    }
}

/// An input of ffmpeg that reads only the disk: `before` tells how to read it.
fn input(args: &mut Vec<OsString>, before: &[&str], path: &Path) {
    args.extend(LOCAL.iter().map(OsString::from));
    args.extend(before.iter().map(OsString::from));
    args.push("-i".into());
    args.push(path.into());
}

/// Counts the inputs: the parts come first, then the metadata, then the cover.
struct Inputs {
    count: usize,
}

impl Inputs {
    /// Adds the input and says its number.
    fn add(&mut self, args: &mut Vec<OsString>, before: &[&str], path: &Path) -> usize {
        input(args, before, path);
        self.count += 1;
        self.count - 1
    }
}

/// The arguments for ffmpeg, without the program itself. Every path is one argument, whatever it holds.
/// ffmpeg may read the parts from the disk only.
///
/// Parts that fit the file type are copied: `-c copy`. Sound without a picture is made into MP3 with
/// libmp3lame at 192 kbit/s, unless it is MP3 already. The file type is named with `-f`, so the
/// ending of `out` does not matter.
///
/// `remove`: each part is read through a list of the pieces that stay, which the step writes next to
/// `out` (`<out>.video.concat`, `<out>.audio.concat`). `metadata` gives title and chapters, `cover`
/// the picture that a player shows as the cover. `cut` is filled by another ticket and does not
/// change the arguments yet.
pub fn arguments(options: &MuxOptions, out: &Path) -> Vec<OsString> {
    let format = choose(options).format;
    let removing = !merge(&options.remove).is_empty();
    let mut args: Vec<OsString> = FRAME.iter().map(OsString::from).collect();
    let mut inputs = Inputs { count: 0 };
    for (kind, part) in [("video", &options.video), ("audio", &options.audio)] {
        match (part, removing) {
            (Some(_), true) => {
                inputs.add(&mut args, &CONCAT, &list_path(out, kind));
            }
            (Some(part), false) => {
                inputs.add(&mut args, &[], part);
            }
            (None, _) => {}
        }
    }
    let metadata = options
        .metadata
        .as_deref()
        .map(|path| inputs.add(&mut args, &META, path));
    let cover = options
        .cover
        .as_deref()
        .map(|path| inputs.add(&mut args, &[], path));
    for map in maps(options) {
        args.push("-map".into());
        args.push(map.into());
    }
    if let Some(cover) = cover {
        let place = usize::from(options.video.is_some());
        args.extend(["-map".into(), format!("{cover}:v").into()]);
        args.extend([
            format!("-disposition:v:{place}").into(),
            "attached_pic".into(),
        ]);
    }
    if let Some(metadata) = metadata {
        for flag in ["-map_metadata", "-map_chapters"] {
            args.extend([flag.into(), metadata.to_string().into()]);
        }
    }
    args.extend(codecs(options, format).iter().map(OsString::from));
    args.push("-f".into());
    args.push(format.muxer().into());
    args.push(out.into());
    args
}
