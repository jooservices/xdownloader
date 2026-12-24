//! Step `mux`: joins picture and sound into one MP4 or MKV with ffmpeg, without encoding again.
//!
//! ffmpeg is a program of others: the step asks for it through [`Tools`], and while the user has not
//! agreed to it every run ends with `tool.off` and the parts stay. The program is started directly
//! with a list of arguments, never through a shell, with a limit of time. It reads the parts from the
//! disk only, so a downloaded file that is a playlist cannot make it open a connection of its own.
//!
//! What is copied into MP4: H.264, H.265, AV1 and VP9 with AAC, MP3, AC-3 and Opus. Vorbis and every
//! other codec need MKV: then MKV is taken, the log says so, and nothing is encoded. Sound without a
//! picture becomes MP3 with libmp3lame at 192 kbit/s, unless it is MP3 already.
//!
//! Wired by later tickets: the programs of others (XDWL-339) as [`Tools`], and the log of the
//! download as [`DownloadLog`].
//!
//! Cover, title, chapters and parts to leave out (XDWL-345): [`metadata_file`] writes the file of
//! title and chapters, the step takes it with the cover and a list of parts to remove. A cover that
//! is not there is left out and the log says `media.no_cover`; the video is complete without it.
//! `cut` of [`MuxOptions`] is filled by XDWL-349; the arguments do not use it yet.
#![deny(missing_docs)]

mod args;
mod cut;
mod format;
mod metadata;
mod name;
mod options;
mod private;
mod process;
mod step;

pub use args::arguments;
pub use metadata::{Chapter, VideoExtras, metadata_file};
pub use options::{Codecs, Container, MuxOptions};
pub use step::{DownloadLog, LONGEST, Mux, Tools};
