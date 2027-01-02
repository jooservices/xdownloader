//! Parsing playlist and channel entries from `yt-dlp -J` JSON output.

use xd_core::control::Failure;

use crate::domain::parse::{RawInfo, clean_text, parse_raw_info};
use crate::domain::sites::is_http_url;

/// Maximum number of playlist entries returned by [`list`].
pub const MAX_ENTRIES: usize = 5_000;

/// Reason attached when a playlist entry is private.
pub const REASON_PRIVATE: &str = "riêng tư";

/// Reason attached when a playlist entry was deleted.
pub const REASON_DELETED: &str = "đã bị xóa";

/// Reason attached when a playlist entry has no usable link for any other reason.
pub const REASON_UNAVAILABLE: &str = "không khả dụng";

/// One entry in a playlist or channel extracted from `yt-dlp -J`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlaylistEntry {
    /// 1-based position in flattened playlist order.
    pub index: u32,
    /// Display title of the entry.
    pub title: String,
    /// Usable `http` or `https` link to the entry, or `None` when unavailable.
    pub link: Option<String>,
    /// Reason why `link` is `None`, or `None` when usable.
    pub reason: Option<String>,
}

fn is_container(info: &RawInfo) -> bool {
    let has_children = info.entries.as_deref().is_some_and(|list| !list.is_empty());
    let is_playlist_kind = info.kind.as_deref().is_some_and(|kind| {
        kind.eq_ignore_ascii_case("playlist") || kind.eq_ignore_ascii_case("multi_video")
    });
    has_children || is_playlist_kind
}

fn unavailable_reason(info: &RawInfo, title: Option<&str>) -> Option<&'static str> {
    if clean_text(info.availability.as_deref())
        .is_some_and(|value| value.eq_ignore_ascii_case("private"))
    {
        return Some(REASON_PRIVATE);
    }
    let text = title?;
    if text.eq_ignore_ascii_case("[private video]") {
        Some(REASON_PRIVATE)
    } else if text.eq_ignore_ascii_case("[deleted video]") {
        Some(REASON_DELETED)
    } else if text.eq_ignore_ascii_case("[unavailable video]") {
        Some(REASON_UNAVAILABLE)
    } else {
        None
    }
}

fn entry_link(info: &RawInfo) -> Option<String> {
    clean_text(info.webpage_url.as_deref())
        .filter(|url| is_http_url(url))
        .or_else(|| clean_text(info.direct.url.as_deref()).filter(|url| is_http_url(url)))
}

fn build_entry(index: u32, item: Option<&RawInfo>) -> PlaylistEntry {
    let Some(info) = item else {
        return PlaylistEntry {
            index,
            title: format!("#{index}"),
            link: None,
            reason: Some(REASON_UNAVAILABLE.to_owned()),
        };
    };
    let raw_title = clean_text(info.title.as_deref());
    let title = raw_title
        .clone()
        .or_else(|| clean_text(info.id.as_deref()))
        .unwrap_or_else(|| format!("#{index}"));
    if let Some(reason) = unavailable_reason(info, raw_title.as_deref()) {
        return PlaylistEntry {
            index,
            title,
            link: None,
            reason: Some(reason.to_owned()),
        };
    }
    match entry_link(info) {
        Some(link) => PlaylistEntry {
            index,
            title,
            link: Some(link),
            reason: None,
        },
        None => PlaylistEntry {
            index,
            title,
            link: None,
            reason: Some(REASON_UNAVAILABLE.to_owned()),
        },
    }
}

fn push_entries<'a>(stack: &mut Vec<Option<&'a RawInfo>>, entries: &'a [Option<RawInfo>]) {
    for item in entries.iter().rev() {
        stack.push(item.as_ref());
    }
}

/// Parses `yt-dlp -J` (flat or full) playlist or channel JSON into ordered entries.
///
/// Nested playlists (such as channel tabs) are flattened in order without recursion. At most
/// [`MAX_ENTRIES`] (5,000) entries are returned; extra entries beyond the limit are truncated.
///
/// # Errors
/// `media.damaged` when `json` is invalid JSON or not a JSON object; `media.empty` when the
/// playlist contains no entries.
pub fn list(json: &str) -> Result<Vec<PlaylistEntry>, Failure> {
    let root = parse_raw_info(json)?;
    let top = root.entries.as_deref().unwrap_or(&[]);
    let mut stack = Vec::with_capacity(top.len());
    push_entries(&mut stack, top);

    let mut out = Vec::new();
    while out.len() < MAX_ENTRIES
        && let Some(item) = stack.pop()
    {
        if let Some(info) = item
            && is_container(info)
        {
            push_entries(&mut stack, info.entries.as_deref().unwrap_or(&[]));
            continue;
        }
        let index = (out.len() + 1) as u32;
        out.push(build_entry(index, item));
    }

    if out.is_empty() {
        return Err(Failure::new("media.empty"));
    }
    Ok(out)
}
