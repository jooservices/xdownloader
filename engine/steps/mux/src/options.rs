//! What the user chose for this step.
use serde::Deserialize;
use std::ops::Range;
use std::path::PathBuf;

/// The file type of the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Container {
    /// MP4.
    Mp4,
    /// Matroska.
    Mkv,
}

/// The codecs of the parts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Codecs {
    /// Codec of the picture, `None` when it is not known.
    pub video: Option<String>,
    /// Codec of the sound, `None` when it is not known.
    pub audio: Option<String>,
}

/// What to join and how.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MuxOptions {
    /// The part with the picture.
    #[serde(default)]
    pub video: Option<PathBuf>,
    /// The part with the sound.
    #[serde(default)]
    pub audio: Option<PathBuf>,
    /// The container the user wants.
    pub to: Container,
    /// The codecs of the parts.
    #[serde(default)]
    pub codecs: Codecs,
    /// A picture for the cover. When the file is not there, the step leaves it out and logs `media.no_cover`.
    #[serde(default)]
    pub cover: Option<PathBuf>,
    /// A file with metadata (FFMETADATA1), as [`metadata_file`](crate::metadata_file) makes it.
    #[serde(default)]
    pub metadata: Option<PathBuf>,
    /// The part to keep, in seconds; filled by XDWL-349.
    #[serde(default)]
    pub cut: Option<Range<f64>>,
    /// Parts to leave out, in seconds.
    #[serde(default)]
    pub remove: Vec<Range<f64>>,
}
