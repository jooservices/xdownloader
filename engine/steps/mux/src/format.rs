//! Which file type the result gets, and why.
use crate::{Codecs, Container, MuxOptions};

/// What ffmpeg writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Format {
    Mp4,
    Mkv,
    Mp3,
}

impl Format {
    /// The name ffmpeg knows the file type by (`-f`), so the ending of the output never decides.
    pub(crate) fn muxer(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "matroska",
            Self::Mp3 => "mp3",
        }
    }

    /// The ending of a file of this type.
    pub(crate) fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Mkv => "mkv",
            Self::Mp3 => "mp3",
        }
    }
}

/// What the options lead to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Choice {
    /// The file type of the result.
    pub(crate) format: Format,
    /// The codec that MP4 cannot hold, when MKV is taken in place of the MP4 the user chose.
    pub(crate) misfit: Option<String>,
}

/// Copied into MP4 as they are. The names are written without dots, dashes and capitals; see [`fits`].
const MP4_VIDEO: [&str; 12] = [
    "h264", "avc", "avc1", "avc3", "h265", "hevc", "hvc1", "hev1", "av1", "av01", "vp9", "vp09",
];
const MP4_AUDIO: [&str; 5] = ["aac", "mp4a", "mp3", "ac3", "opus"];

fn tidy(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '.' | '-' | '_' | ' '))
        .collect()
}

/// Does the codec belong to the list? The name may be written as a person writes it (`H.264`,
/// `AC-3`), as ffprobe says it (`h264`, `ac3`) or as a sample entry (`avc1.640028`, `mp4a.40.2`).
fn fits(codec: &str, known: &[&str]) -> bool {
    let lower = codec.to_lowercase();
    let head = lower.split('.').next().unwrap_or_default();
    known.contains(&tidy(head).as_str()) || known.contains(&tidy(&lower).as_str())
}

/// The first codec that MP4 cannot hold without encoding. A codec that is not named is not an objection.
fn misfit(codecs: &Codecs) -> Option<&str> {
    let video = codecs
        .video
        .as_deref()
        .filter(|codec| !fits(codec, &MP4_VIDEO));
    let audio = codecs
        .audio
        .as_deref()
        .filter(|codec| !fits(codec, &MP4_AUDIO));
    video.or(audio)
}

/// Is the sound MP3 already, so it is copied and not encoded again?
pub(crate) fn is_mp3(codecs: &Codecs) -> bool {
    codecs
        .audio
        .as_deref()
        .is_some_and(|codec| fits(codec, &["mp3"]))
}

/// Sound without a picture is MP3. Else the user chooses, unless MP4 cannot hold what is copied: then it is MKV.
pub(crate) fn choose(options: &MuxOptions) -> Choice {
    let (format, misfit) = if options.video.is_none() && options.audio.is_some() {
        (Format::Mp3, None)
    } else {
        match (options.to, misfit(&options.codecs)) {
            (Container::Mp4, None) => (Format::Mp4, None),
            (Container::Mp4, Some(codec)) => (Format::Mkv, Some(codec.to_owned())),
            (Container::Mkv, _) => (Format::Mkv, None),
        }
    };
    Choice { format, misfit }
}
