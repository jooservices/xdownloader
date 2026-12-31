//! Pure HTML link extraction: turns a page into deduplicated absolute links in page order.

use std::collections::HashSet;
use std::sync::OnceLock;

use scraper::{ElementRef, Html, Selector};
use url::Url;
use xd_core::names::{System, decode, legal};
use xd_core::source::{Found, FoundKind, Purpose, Request};

/// Maximum number of links extracted from one page.
pub const MAX_LINKS: usize = 5_000;

/// Extracts absolute `http`/`https` links, pictures, and media sources in page order, each once.
#[must_use]
pub fn links(html: &str, base: &Url) -> Vec<Found> {
    page_links(html, base).1
}

/// Extracts the trimmed `<title>` of an HTML document, if non-empty.
#[must_use]
pub fn title(html: &str) -> Option<String> {
    extract_title(&Html::parse_document(html))
}

/// Parses `html` once and returns its `<title>` and deduplicated absolute links in page order.
#[must_use]
pub fn page_links(html: &str, base: &Url) -> (Option<String>, Vec<Found>) {
    let document = Html::parse_document(html);
    let page_title = extract_title(&document);
    let effective_base = resolve_base(&document, base);
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for element in document.select(media_selector()) {
        if found.len() >= MAX_LINKS {
            break;
        }
        collect_element(element, &effective_base, base, &mut seen, &mut found);
    }
    (page_title, found)
}

/// Derives a display-safe file name from a URL's path or host.
#[must_use]
pub fn name_from_url(url: &Url) -> String {
    let raw = url_path_name(url)
        .or_else(|| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    legal(&raw, System::Linux)
}

/// Infers [`FoundKind`] from a MIME `Content-Type` header value and URL.
#[must_use]
pub fn kind_from_content_type(content_type: Option<&str>, url: &Url) -> FoundKind {
    let mime = content_type
        .and_then(|v| v.split(';').next())
        .map(|v| v.trim().to_ascii_lowercase());
    match mime.as_deref() {
        Some(m) if m.starts_with("image/") => FoundKind::Image,
        Some(m) if m.starts_with("video/") || m.starts_with("audio/") => FoundKind::Media,
        Some("text/html" | "application/xhtml+xml") => FoundKind::Page,
        _ => kind_from_url(url),
    }
}

fn title_selector() -> &'static Selector {
    static SELECTOR: OnceLock<Selector> = OnceLock::new();
    SELECTOR.get_or_init(|| Selector::parse("title").expect("valid selector"))
}

fn base_selector() -> &'static Selector {
    static SELECTOR: OnceLock<Selector> = OnceLock::new();
    SELECTOR.get_or_init(|| Selector::parse("base[href]").expect("valid selector"))
}

fn media_selector() -> &'static Selector {
    static SELECTOR: OnceLock<Selector> = OnceLock::new();
    SELECTOR.get_or_init(|| {
        Selector::parse(
            "a[href], img[src], img[srcset], source[src], source[srcset], video[src], audio[src]",
        )
        .expect("valid selector")
    })
}

fn extract_title(document: &Html) -> Option<String> {
    let element = document.select(title_selector()).next()?;
    let joined: String = element.text().collect();
    let compact: String = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    (!compact.is_empty()).then_some(compact)
}

fn resolve_base(document: &Html, base: &Url) -> Url {
    document
        .select(base_selector())
        .next()
        .and_then(|el| el.value().attr("href"))
        .and_then(|href| base.join(href.trim()).ok())
        .filter(is_http)
        .unwrap_or_else(|| base.clone())
}

fn is_http(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

fn collect_element(
    element: ElementRef<'_>,
    effective_base: &Url,
    page: &Url,
    seen: &mut HashSet<String>,
    found: &mut Vec<Found>,
) {
    let tag = element.value().name();
    let raw_urls = element_urls(element, tag);
    for raw in raw_urls {
        if found.len() >= MAX_LINKS {
            break;
        }
        let Some(url) = resolve_link(&raw, effective_base) else {
            continue;
        };
        let link = url.as_str().to_owned();
        if !seen.insert(link.clone()) {
            continue;
        }
        let kind = classify_element(element, tag, &url);
        let name = choose_name(element, tag, &url);
        found.push(Found {
            request: Request {
                link,
                page: Some(page.as_str().to_owned()),
                purpose: Purpose::Page,
                ..Request::default()
            },
            name,
            size: None,
            kind,
        });
    }
}

fn element_urls(element: ElementRef<'_>, tag: &str) -> Vec<String> {
    let mut urls = Vec::new();
    let primary = if tag == "a" { "href" } else { "src" };
    if let Some(value) = element.value().attr(primary) {
        urls.push(value.to_owned());
    }
    if matches!(tag, "img" | "source")
        && let Some(srcset) = element.value().attr("srcset")
    {
        urls.extend(parse_srcset(srcset));
    }
    urls
}

fn parse_srcset(srcset: &str) -> Vec<String> {
    srcset
        .split(',')
        .filter_map(|entry| entry.split_whitespace().next())
        .map(str::to_owned)
        .collect()
}

fn resolve_link(raw: &str, base: &Url) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let mut url = base.join(trimmed).ok()?;
    if !is_http(&url) {
        return None;
    }
    url.set_fragment(None);
    Some(url)
}

fn classify_element(element: ElementRef<'_>, tag: &str, url: &Url) -> FoundKind {
    match tag {
        "img" => FoundKind::Image,
        "video" | "audio" => FoundKind::Media,
        "source" => classify_source(element, url),
        "a" if element.value().attr("download").is_some() => FoundKind::File,
        _ => kind_from_url(url),
    }
}

fn classify_source(element: ElementRef<'_>, url: &Url) -> FoundKind {
    if let Some(mime) = element.value().attr("type") {
        return kind_from_content_type(Some(mime), url);
    }
    let parent = element
        .parent()
        .and_then(ElementRef::wrap)
        .map(|el| el.value().name());
    match parent {
        Some("picture") => FoundKind::Image,
        Some("video" | "audio") => FoundKind::Media,
        _ => kind_from_url(url),
    }
}

fn kind_from_url(url: &Url) -> FoundKind {
    let path = url.path();
    if path.is_empty() || path.ends_with('/') {
        return FoundKind::Page;
    }
    let segment = path.rsplit('/').next().unwrap_or_default();
    let ext = segment
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    match ext.as_deref() {
        Some(
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "svg" | "avif" | "bmp" | "ico" | "tiff"
            | "tif" | "heic" | "heif",
        ) => FoundKind::Image,
        Some(
            "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "flv" | "wmv" | "ts" | "m3u8" | "mpd"
            | "mp3" | "flac" | "wav" | "ogg" | "opus" | "aac" | "m4a" | "wma",
        ) => FoundKind::Media,
        Some("html" | "htm" | "xhtml" | "php" | "asp" | "aspx" | "jsp") => FoundKind::Page,
        _ => FoundKind::File,
    }
}

fn choose_name(element: ElementRef<'_>, tag: &str, url: &Url) -> String {
    if tag == "a"
        && let Some(download) = element
            .value()
            .attr("download")
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        return legal(download, System::Linux);
    }
    if let Some(name) = url_path_name(url) {
        return legal(&name, System::Linux);
    }
    let fallback = element_label(element, tag)
        .or_else(|| url.host_str().map(str::to_owned))
        .unwrap_or_default();
    legal(&fallback, System::Linux)
}

fn element_label(element: ElementRef<'_>, tag: &str) -> Option<String> {
    if tag == "img" {
        return element
            .value()
            .attr("alt")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    let text: String = element.text().collect();
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!compact.is_empty()).then_some(compact)
}

fn url_path_name(url: &Url) -> Option<String> {
    let segment = url.path_segments()?.rfind(|s| !s.is_empty())?;
    let bytes = percent_decode(segment.as_bytes());
    let decoded = decode(&bytes, None);
    let trimmed = decoded.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn percent_decode(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        if raw[index] == b'%'
            && index + 2 < raw.len()
            && let (Some(hi), Some(lo)) = (hex(raw[index + 1]), hex(raw[index + 2]))
        {
            out.push((hi << 4) | lo);
            index += 3;
            continue;
        }
        out.push(raw[index]);
        index += 1;
    }
    out
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
