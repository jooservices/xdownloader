//! Pure parser for `yt-dlp -J` JSON output.

use std::cmp::Reverse;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::json;
use xd_core::control::Failure;
use xd_core::source::{Found, FoundKind, Purpose, Request};

use crate::domain::sites::is_http_url;

/// Key in `Request::options` where [`MediaMeta`] is stored.
pub const OPTIONS_KEY: &str = "yt-dlp";

/// One separate audio track that can be muxed with a video-only stream.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioTrack {
    /// Language code reported by `yt-dlp`, or `"und"` when absent.
    pub language: String,
    /// Direct URL of the audio stream.
    pub url: String,
    /// Format identifier reported by `yt-dlp`.
    pub format_id: String,
    /// Audio codec name, if known.
    pub acodec: Option<String>,
    /// File container extension, if known.
    pub ext: Option<String>,
    /// Stream size in bytes, if known.
    pub size: Option<u64>,
}

/// Structured media details carried inside `Found.request.options["yt-dlp"]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaMeta {
    /// Video height in pixels, or `None` for audio-only entries.
    pub height: Option<u32>,
    /// Available audio languages for this entry.
    pub audio: Vec<String>,
    /// Video codec name, if known.
    pub vcodec: Option<String>,
    /// Audio codec name, if known.
    pub acodec: Option<String>,
    /// Container extension, if known.
    pub ext: Option<String>,
    /// Format identifier reported by `yt-dlp`.
    pub format_id: String,
    /// Separate audio tracks to mux when the video stream has no audio.
    pub audio_tracks: Vec<AudioTrack>,
}

#[derive(Clone, Deserialize)]
pub(crate) struct RawFormat {
    #[serde(default)]
    format_id: String,
    #[serde(default)]
    pub(crate) url: Option<String>,
    #[serde(default)]
    ext: Option<String>,
    #[serde(default)]
    height: Option<u32>,
    #[serde(default)]
    vcodec: Option<String>,
    #[serde(default)]
    acodec: Option<String>,
    #[serde(default)]
    language: Option<String>,
    #[serde(default)]
    filesize: Option<u64>,
    #[serde(default)]
    filesize_approx: Option<u64>,
    #[serde(default)]
    tbr: Option<f64>,
    #[serde(default)]
    abr: Option<f64>,
    #[serde(default)]
    http_headers: BTreeMap<String, String>,
}

#[derive(Deserialize)]
pub(crate) struct RawInfo {
    #[serde(default, rename = "_type")]
    pub(crate) kind: Option<String>,
    #[serde(default)]
    pub(crate) id: Option<String>,
    #[serde(default)]
    pub(crate) title: Option<String>,
    #[serde(default)]
    pub(crate) webpage_url: Option<String>,
    #[serde(default)]
    pub(crate) availability: Option<String>,
    #[serde(flatten)]
    pub(crate) direct: RawFormat,
    #[serde(default)]
    formats: Vec<RawFormat>,
    #[serde(default)]
    pub(crate) entries: Option<Vec<Option<RawInfo>>>,
}

/// Extracts [`MediaMeta`] stored in `found.request.options["yt-dlp"]`.
#[must_use]
pub fn media_meta(found: &Found) -> Option<MediaMeta> {
    let value = found.request.options.get(OPTIONS_KEY)?;
    serde_json::from_value(value.clone()).ok()
}

pub(crate) fn clean_text(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn clean_codec(raw: Option<&str>) -> Option<String> {
    clean_text(raw).filter(|c| !c.eq_ignore_ascii_case("none"))
}

fn has_video(fmt: &RawFormat) -> bool {
    clean_codec(fmt.vcodec.as_deref()).is_some()
        || (fmt.vcodec.is_none() && fmt.height.is_some_and(|h| h > 0))
}

fn has_audio(fmt: &RawFormat, video: bool) -> bool {
    clean_codec(fmt.acodec.as_deref()).is_some()
        || (fmt.acodec.is_none() && (!video || fmt.vcodec.is_none()))
}

fn fmt_size(fmt: &RawFormat) -> Option<u64> {
    fmt.filesize.or(fmt.filesize_approx)
}

fn bitrate_score(fmt: &RawFormat) -> u64 {
    let kbps = fmt.abr.or(fmt.tbr).unwrap_or(0.0).max(0.0);
    (kbps * 1_000.0) as u64
}

fn valid_url(fmt: &RawFormat) -> Option<&str> {
    fmt.url.as_deref().filter(|link| is_http_url(link))
}

fn collect_audio_tracks(formats: &[RawFormat]) -> Vec<AudioTrack> {
    let mut best: BTreeMap<String, (u64, u64, AudioTrack)> = BTreeMap::new();
    for fmt in formats {
        let Some(url) = valid_url(fmt) else {
            continue;
        };
        if has_video(fmt) || !has_audio(fmt, false) {
            continue;
        }
        let language = clean_text(fmt.language.as_deref()).unwrap_or_else(|| "und".into());
        let size = fmt_size(fmt);
        let rank = (bitrate_score(fmt), size.unwrap_or(0));
        let track = AudioTrack {
            language: language.clone(),
            url: url.to_owned(),
            format_id: fmt.format_id.clone(),
            acodec: clean_codec(fmt.acodec.as_deref()),
            ext: clean_text(fmt.ext.as_deref()),
            size,
        };
        let replace = best
            .get(&language)
            .is_none_or(|(br, sz, _)| rank > (*br, *sz));
        if replace {
            best.insert(language, (rank.0, rank.1, track));
        }
    }
    best.into_values().map(|(_, _, track)| track).collect()
}

fn merged_headers(
    base: &BTreeMap<String, String>,
    overrides: &BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut combined = base.clone();
    for (k, v) in overrides {
        combined.insert(k.clone(), v.clone());
    }
    combined.into_iter().collect()
}

fn meta_to_value(meta: &MediaMeta) -> serde_json::Value {
    let tracks: Vec<serde_json::Value> = meta
        .audio_tracks
        .iter()
        .map(|track| {
            json!({
                "language": track.language,
                "url": track.url,
                "format_id": track.format_id,
                "acodec": track.acodec,
                "ext": track.ext,
                "size": track.size,
            })
        })
        .collect();
    json!({
        "height": meta.height,
        "audio": meta.audio,
        "vcodec": meta.vcodec,
        "acodec": meta.acodec,
        "ext": meta.ext,
        "format_id": meta.format_id,
        "audio_tracks": tracks,
    })
}

fn video_name(title: &str, height: Option<u32>) -> String {
    match height {
        Some(h) if h > 0 => format!("{title} ({h}p)"),
        _ => title.to_owned(),
    }
}

fn build_request(
    link: String,
    page: Option<String>,
    headers: Vec<(String, String)>,
    meta: &MediaMeta,
) -> Request {
    let mut options = BTreeMap::new();
    options.insert(OPTIONS_KEY.into(), meta_to_value(meta));
    Request {
        link,
        page,
        headers,
        purpose: Purpose::Page,
        options,
        ..Request::default()
    }
}

fn build_video_found(
    title: &str,
    page: Option<&str>,
    base_headers: &BTreeMap<String, String>,
    fmt: &RawFormat,
    audio_tracks: &[AudioTrack],
) -> Found {
    let link = fmt.url.clone().unwrap_or_default();
    let muxed = has_audio(fmt, true);
    let (audio, tracks, size) = if muxed {
        let langs = clean_text(fmt.language.as_deref()).into_iter().collect();
        (langs, Vec::new(), fmt_size(fmt))
    } else {
        let langs = audio_tracks.iter().map(|t| t.language.clone()).collect();
        let primary_audio_size = audio_tracks.first().and_then(|t| t.size);
        let total = fmt_size(fmt)
            .and_then(|v| primary_audio_size.map(|a| v.saturating_add(a)))
            .or_else(|| fmt_size(fmt));
        (langs, audio_tracks.to_vec(), total)
    };
    let meta = MediaMeta {
        height: fmt.height,
        audio,
        vcodec: clean_codec(fmt.vcodec.as_deref()),
        acodec: clean_codec(fmt.acodec.as_deref()),
        ext: clean_text(fmt.ext.as_deref()),
        format_id: fmt.format_id.clone(),
        audio_tracks: tracks,
    };
    Found {
        request: build_request(
            link,
            page.map(ToOwned::to_owned),
            merged_headers(base_headers, &fmt.http_headers),
            &meta,
        ),
        name: video_name(title, fmt.height),
        size,
        kind: FoundKind::Media,
    }
}

fn build_audio_found(
    title: &str,
    page: Option<&str>,
    base_headers: &BTreeMap<String, String>,
    track: &AudioTrack,
) -> Found {
    let meta = MediaMeta {
        height: None,
        audio: vec![track.language.clone()],
        vcodec: None,
        acodec: track.acodec.clone(),
        ext: track.ext.clone(),
        format_id: track.format_id.clone(),
        audio_tracks: Vec::new(),
    };
    Found {
        request: build_request(
            track.url.clone(),
            page.map(ToOwned::to_owned),
            base_headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            &meta,
        ),
        name: format!("{title} (audio)"),
        size: track.size,
        kind: FoundKind::Media,
    }
}

fn fallback_format(info: &RawInfo) -> Option<RawFormat> {
    info.direct.url.as_ref()?;
    let mut fmt = info.direct.clone();
    if fmt.format_id.is_empty() {
        fmt.format_id = info.id.clone().unwrap_or_default();
    }
    fmt.http_headers.clear();
    Some(fmt)
}

fn collect_info(info: &RawInfo, out: &mut Vec<Found>) {
    let entries = info.entries.as_deref().unwrap_or(&[]);
    if !entries.is_empty() {
        for entry in entries.iter().flatten() {
            collect_info(entry, out);
        }
        return;
    }
    let single;
    let formats: &[RawFormat] = if !info.formats.is_empty() {
        &info.formats
    } else if let Some(fmt) = fallback_format(info) {
        single = [fmt];
        &single
    } else {
        return;
    };
    let title = clean_text(info.title.as_deref())
        .or_else(|| clean_text(info.id.as_deref()))
        .unwrap_or_else(|| "media".into());
    let page = clean_text(info.webpage_url.as_deref());
    let audio_tracks = collect_audio_tracks(formats);
    let mut videos: Vec<&RawFormat> = formats
        .iter()
        .filter(|fmt| valid_url(fmt).is_some() && has_video(fmt))
        .collect();
    if videos.is_empty() {
        for track in &audio_tracks {
            out.push(build_audio_found(
                &title,
                page.as_deref(),
                &info.direct.http_headers,
                track,
            ));
        }
        return;
    }
    videos.sort_by_key(|fmt| {
        (
            Reverse(fmt.height.unwrap_or(0)),
            Reverse(bitrate_score(fmt)),
            fmt.format_id.as_str(),
        )
    });
    for fmt in videos {
        out.push(build_video_found(
            &title,
            page.as_deref(),
            &info.direct.http_headers,
            fmt,
            &audio_tracks,
        ));
    }
}

/// Parses a raw `yt-dlp -J` JSON object into [`RawInfo`].
pub(crate) fn parse_raw_info(json: &str) -> Result<RawInfo, Failure> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|_| Failure::new("media.damaged"))?;
    if !value.is_object() {
        return Err(Failure::new("media.damaged"));
    }
    serde_json::from_value(value).map_err(|_| Failure::new("media.damaged"))
}

/// Parses `yt-dlp -J` JSON output into downloadable media entries.
///
/// # Errors
/// `media.damaged` when `json` is not valid JSON or not an object; `media.empty` when no usable
/// media streams are present.
pub fn read(json: &str) -> Result<Vec<Found>, Failure> {
    let info = parse_raw_info(json)?;
    let mut out = Vec::new();
    collect_info(&info, &mut out);
    if out.is_empty() {
        return Err(Failure::new("media.empty"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_media_meta_returns_none_when_absent_or_invalid() {
        let found = Found {
            request: Request::default(),
            name: "x".into(),
            size: None,
            kind: FoundKind::Media,
        };
        assert!(media_meta(&found).is_none());
    }

    #[test]
    fn test_audio_track_dedup_picks_higher_bitrate_and_format_headers_override() {
        let json = serde_json::json!({
            "http_headers": { "User-Agent": "Base/1", "Accept": "*/*" },
            "formats": [
                {
                    "format_id": "bad_url",
                    "url": "ftp://invalid.example/v.mp4",
                    "vcodec": "avc1",
                    "acodec": "none"
                },
                {
                    "format_id": "v1",
                    "url": "https://cdn.example.com/v.mp4",
                    "vcodec": "avc1",
                    "acodec": "none",
                    "http_headers": { "User-Agent": "Override/2" }
                },
                {
                    "format_id": "a_low",
                    "url": "https://cdn.example.com/a-low.m4a",
                    "vcodec": "none",
                    "acodec": "mp4a",
                    "language": "en",
                    "abr": 64.0
                },
                {
                    "format_id": "a_high",
                    "url": "https://cdn.example.com/a-high.m4a",
                    "vcodec": "none",
                    "acodec": "mp4a",
                    "language": "en",
                    "abr": 192.0
                },
                {
                    "format_id": "a_lower_again",
                    "url": "https://cdn.example.com/a-low2.m4a",
                    "vcodec": "none",
                    "acodec": "mp4a",
                    "language": "en",
                    "abr": 32.0
                }
            ]
        })
        .to_string();
        let found = read(&json).expect("valid");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "media");
        assert_eq!(
            found[0].request.headers,
            vec![
                ("Accept".into(), "*/*".into()),
                ("User-Agent".into(), "Override/2".into()),
            ]
        );
        let meta = media_meta(&found[0]).expect("meta");
        assert_eq!(meta.audio_tracks.len(), 1);
        assert_eq!(meta.audio_tracks[0].format_id, "a_high");
    }

    #[test]
    fn test_read_covers_edge_cases_zero_height_und_audio_headers_and_bad_field_type() {
        // Invalid field type inside an otherwise valid JSON object
        assert_eq!(
            read(r#"{"height": "not-a-number"}"#).unwrap_err().code,
            "media.damaged"
        );

        // Audio-only with missing language ("und"), missing acodec, and base http_headers
        let audio_und = serde_json::json!({
            "title": "Podcast",
            "http_headers": { "User-Agent": "UA/1" },
            "formats": [{
                "format_id": "a0",
                "url": "https://cdn.example.com/pod.mp3",
                "vcodec": "none"
            }]
        })
        .to_string();
        let found = read(&audio_und).expect("audio und");
        assert_eq!(
            found[0].request.headers,
            vec![("User-Agent".into(), "UA/1".into())]
        );
        let meta = media_meta(&found[0]).expect("meta");
        assert_eq!(meta.audio, vec!["und"]);

        // Video with height = 0 (no "0p" suffix in name)
        let zero_height = serde_json::json!({
            "title": "ZeroH",
            "formats": [{
                "format_id": "v0",
                "url": "https://cdn.example.com/z.mp4",
                "height": 0,
                "vcodec": "avc1",
                "acodec": "none"
            }]
        })
        .to_string();
        let found = read(&zero_height).expect("zero height");
        assert_eq!(found[0].name, "ZeroH");
    }
}
