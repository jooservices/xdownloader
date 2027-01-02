//! Paginated album and profile image resolver.
//!
//! Walks pages using `rel="next"` links, collecting deduplicated [`FoundKind::Image`] entries in
//! first-seen order. Signed site rules (`XDWL-281`) will attach to the fallback path in
//! [`next_page`] once implemented.

use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::header::{ACCEPT_ENCODING, HeaderName, HeaderValue, LOCATION, RETRY_AFTER, USER_AGENT};
use hyper::{HeaderMap, Method, Request as HttpRequest, Response, StatusCode, Uri};
use scraper::{ElementRef, Html, Selector};
use tokio::time::{Instant, sleep, timeout_at};
use url::Url;
use xd_core::control::Failure;
use xd_core::lane::Lane;
use xd_core::names::{System, legal};
use xd_core::source::{
    Fit, Found, FoundKind, Purpose, Request, Resolver, SourceError, is_secret_header,
};
use xd_net_kit::{Client, Proxy, bad_link, interrupted, next_hop, proxy_of};

use crate::domain::sites::{is_http_url, parse_http_url};

/// Maximum number of pages fetched for one album or profile resolution.
pub const MAX_PAGES: usize = 200;

/// Maximum number of deduplicated pictures collected for one album or profile resolution.
pub const MAX_PICTURES: usize = 10_000;

/// Default wait between consecutive page requests (1 second).
pub const PAGE_DELAY: Duration = Duration::from_secs(1);

/// Maximum HTML bytes read from a single page (5 MB).
pub const MAX_PAGE_BYTES: usize = 5 * 1_000_000;

/// Default per-page network timeout (30 seconds).
pub const PAGE_TIMEOUT: Duration = Duration::from_secs(30);

const STRIPPED_REQUEST_HEADERS: [&str; 5] = [
    "host",
    "connection",
    "content-length",
    "transfer-encoding",
    "accept-encoding",
];

/// Resolves paginated albums and social media profiles into ordered, deduplicated picture links.
pub struct Album {
    max_pages: usize,
    max_pictures: usize,
    page_delay: Duration,
    max_page_bytes: usize,
    page_timeout: Duration,
}

impl Default for Album {
    fn default() -> Self {
        Self::new()
    }
}

impl Album {
    /// Creates an album resolver with the standard page, picture, byte, timeout, and delay limits.
    #[must_use]
    pub fn new() -> Self {
        Self {
            max_pages: MAX_PAGES,
            max_pictures: MAX_PICTURES,
            page_delay: PAGE_DELAY,
            max_page_bytes: MAX_PAGE_BYTES,
            page_timeout: PAGE_TIMEOUT,
        }
    }

    /// Overrides the wait between consecutive pages.
    #[must_use]
    pub fn with_page_delay(mut self, delay: Duration) -> Self {
        self.page_delay = delay;
        self
    }

    /// Overrides the maximum page count and maximum picture count.
    #[must_use]
    pub fn with_limits(mut self, max_pages: usize, max_pictures: usize) -> Self {
        self.max_pages = max_pages;
        self.max_pictures = max_pictures;
        self
    }

    /// Overrides the maximum HTML bytes read per page.
    #[must_use]
    pub fn with_max_page_bytes(mut self, bytes: usize) -> Self {
        self.max_page_bytes = bytes;
        self
    }

    /// Overrides the per-page network timeout.
    #[must_use]
    pub fn with_page_timeout(mut self, timeout: Duration) -> Self {
        self.page_timeout = timeout;
        self
    }
}

/// Finds the next page link in `html` resolved against `base`.
///
/// Inspects `<link rel="next">` and `<a rel="next">` (space-separated, ASCII case-insensitive).
/// Signed site rules (`XDWL-281`) will plug into the fallback path here once available.
#[must_use]
pub fn next_page(html: &str, base: &Url) -> Option<String> {
    let doc = Html::parse_document(html);
    next_page_url(&doc, base).map(String::from)
}

#[async_trait]
impl Resolver for Album {
    fn id(&self) -> &str {
        "album"
    }

    fn fit(&self, req: &Request) -> Fit {
        if is_http_url(&req.link) {
            Fit::Generic
        } else {
            Fit::No
        }
    }

    async fn expand(&self, req: &Request, lane: &dyn Lane) -> Result<Vec<Found>, SourceError> {
        let mut current = parse_http_url(&req.link).ok_or_else(bad_link)?;
        current.set_fragment(None);
        let initial_url = current.clone();
        let proxy = proxy_of(req).map_err(SourceError::Permanent)?;

        let mut visited = HashSet::new();
        let mut seen_pictures = HashSet::new();
        let mut pictures = Vec::new();
        let mut pages_read = 0_usize;

        while pages_read < self.max_pages && pictures.len() < self.max_pictures {
            if !visited.insert(current.as_str().to_owned()) {
                break;
            }
            if pages_read > 0 && !self.page_delay.is_zero() {
                sleep(self.page_delay).await;
            }
            let page_headers = headers_for_page(&initial_url, &current, &req.headers);
            let page_purpose = purpose_for_page(&initial_url, &current, req.purpose);
            let fetched = fetch_page(
                http_client(),
                lane,
                PageFetch {
                    start: &current,
                    headers: &page_headers,
                    purpose: page_purpose,
                    proxy: proxy.as_ref(),
                    max_bytes: self.max_page_bytes,
                    timeout: self.page_timeout,
                },
            )
            .await?;

            visited.insert(fetched.url.as_str().to_owned());
            pages_read += 1;

            let doc = Html::parse_document(&fetched.html);
            collect_pictures(
                &doc,
                &fetched.url,
                &mut seen_pictures,
                &mut pictures,
                self.max_pictures,
            );

            let Some(next) = next_page_url(&doc, &fetched.url) else {
                break;
            };
            current = next;
        }

        Ok(pictures)
    }
}

struct PageFetch<'a> {
    start: &'a Url,
    headers: &'a [(String, String)],
    purpose: Purpose,
    proxy: Option<&'a Proxy>,
    max_bytes: usize,
    timeout: Duration,
}

struct FetchedPage {
    url: Url,
    html: String,
}

fn http_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(Client::system)
}

fn base_selector() -> &'static Selector {
    static SELECTOR: OnceLock<Selector> = OnceLock::new();
    SELECTOR.get_or_init(|| Selector::parse("base[href]").expect("valid base selector"))
}

fn next_selector() -> &'static Selector {
    static SELECTOR: OnceLock<Selector> = OnceLock::new();
    SELECTOR.get_or_init(|| Selector::parse("link[rel][href], a[rel][href]").expect("valid next"))
}

fn picture_selector() -> &'static Selector {
    static SELECTOR: OnceLock<Selector> = OnceLock::new();
    SELECTOR.get_or_init(|| {
        Selector::parse(
            "img[src], img[srcset], picture > source[src], picture > source[srcset], a[href]",
        )
        .expect("valid picture selector")
    })
}

fn effective_base(doc: &Html, fallback: &Url) -> Url {
    doc.select(base_selector())
        .next()
        .and_then(|el| el.value().attr("href"))
        .and_then(|href| fallback.join(href.trim()).ok())
        .filter(|url| matches!(url.scheme(), "http" | "https"))
        .unwrap_or_else(|| fallback.clone())
}

fn next_page_url(doc: &Html, base: &Url) -> Option<Url> {
    let origin_base = effective_base(doc, base);
    // Extension point for XDWL-281 signed site rules: fall back to the matched site rule
    // when no `rel="next"` link is present on the page.
    rel_next_url(doc, &origin_base)
}

fn rel_next_url(doc: &Html, base: &Url) -> Option<Url> {
    doc.select(next_selector()).find_map(|el| {
        let rel = el.value().attr("rel").unwrap_or_default();
        if !rel
            .split_ascii_whitespace()
            .any(|token| token.eq_ignore_ascii_case("next"))
        {
            return None;
        }
        resolve_http_url(el.value().attr("href").unwrap_or_default(), base)
    })
}

fn resolve_http_url(raw: &str, base: &Url) -> Option<Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let mut resolved = base.join(trimmed).ok()?;
    if !matches!(resolved.scheme(), "http" | "https") {
        return None;
    }
    resolved.set_fragment(None);
    Some(resolved)
}

fn collect_pictures(
    doc: &Html,
    page_url: &Url,
    seen: &mut HashSet<String>,
    out: &mut Vec<Found>,
    limit: usize,
) {
    let base = effective_base(doc, page_url);
    for element in doc.select(picture_selector()) {
        let alt = element.value().attr("alt");
        for url in element_image_urls(element, &base) {
            if out.len() >= limit {
                return;
            }
            let link = url.as_str().to_owned();
            if seen.insert(link.clone()) {
                out.push(Found {
                    request: Request {
                        link,
                        page: Some(page_url.as_str().to_owned()),
                        purpose: Purpose::Page,
                        ..Request::default()
                    },
                    name: picture_name(alt, &url),
                    size: None,
                    kind: FoundKind::Image,
                });
            }
        }
    }
}

fn element_image_urls(element: ElementRef<'_>, base: &Url) -> Vec<Url> {
    if element.value().name() == "a" {
        return resolve_http_url(element.value().attr("href").unwrap_or_default(), base)
            .filter(|url| is_image_extension(url.path()))
            .into_iter()
            .collect();
    }
    let mut urls = Vec::new();
    if let Some(src) = element.value().attr("src")
        && let Some(url) = resolve_http_url(src, base)
    {
        urls.push(url);
    }
    if let Some(srcset) = element.value().attr("srcset") {
        for candidate in srcset
            .split(',')
            .filter_map(|entry| entry.split_whitespace().next())
        {
            if let Some(url) = resolve_http_url(candidate, base) {
                urls.push(url);
            }
        }
    }
    urls
}

fn is_image_extension(path: &str) -> bool {
    if path.ends_with('/') {
        return false;
    }
    let Some((_, ext)) = path.rsplit('/').next().unwrap_or_default().rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "webp"
            | "avif"
            | "svg"
            | "bmp"
            | "ico"
            | "tiff"
            | "tif"
            | "heic"
            | "heif"
    )
}

fn picture_name(alt: Option<&str>, url: &Url) -> String {
    let from_path = url.path().rsplit('/').find(|seg| !seg.is_empty());
    let candidate = from_path
        .or_else(|| alt.map(str::trim).filter(|text| !text.is_empty()))
        .unwrap_or("image");
    legal(candidate, System::Linux)
}

fn purpose_for_page(initial: &Url, target: &Url, initial_purpose: Purpose) -> Purpose {
    if initial.origin() == target.origin() {
        initial_purpose
    } else {
        Purpose::Page
    }
}

fn headers_for_page(
    initial: &Url,
    target: &Url,
    raw: &[(String, String)],
) -> Vec<(String, String)> {
    if initial.origin() == target.origin() {
        return raw.to_vec();
    }
    raw.iter()
        .filter(|(name, _)| {
            !is_secret_header(name) && !name.eq_ignore_ascii_case("proxy-authorization")
        })
        .cloned()
        .collect()
}

async fn fetch_page(
    client: &Client,
    lane: &dyn Lane,
    plan: PageFetch<'_>,
) -> Result<FetchedPage, SourceError> {
    let deadline = Instant::now() + plan.timeout;
    let mut url = plan.start.clone();
    let mut headers = plan.headers.to_vec();
    let mut purpose = plan.purpose;
    let mut hop = 0_u8;

    let response = loop {
        let req = build_get_request(&url, &headers, purpose, plan.proxy)?;
        let resp = timeout_at(deadline, client.send(lane, req))
            .await
            .map_err(|_| unreachable())??;
        let Some(location) = redirect_location(&resp) else {
            break resp;
        };
        let (next_url, next_headers) =
            next_hop(&url, &location, &headers, hop).map_err(SourceError::Permanent)?;
        purpose = purpose_for_page(plan.start, &next_url, purpose);
        url = next_url;
        url.set_fragment(None);
        headers = next_headers;
        hop += 1;
    };

    check_status(response.status(), response.headers())?;
    let body = read_body(response.into_body(), plan.max_bytes, deadline).await?;
    Ok(FetchedPage {
        url,
        html: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn parse_uri(raw: &str) -> Result<Uri, SourceError> {
    raw.parse::<Uri>().map_err(|_| bad_link())
}

fn build_get_request(
    url: &Url,
    headers: &[(String, String)],
    purpose: Purpose,
    proxy: Option<&Proxy>,
) -> Result<HttpRequest<Bytes>, SourceError> {
    let mut clean = url.clone();
    let _ = clean.set_username("");
    let _ = clean.set_password(None);
    clean.set_fragment(None);
    let uri = parse_uri(clean.as_str())?;

    let mut request = HttpRequest::new(Bytes::new());
    *request.method_mut() = Method::GET;
    *request.uri_mut() = uri;
    *request.headers_mut() = sanitize_headers(headers);
    request.extensions_mut().insert(purpose);
    if let Some(proxy) = proxy {
        request.extensions_mut().insert(proxy.clone());
    }
    Ok(request)
}

fn sanitize_headers(raw: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in raw {
        if STRIPPED_REQUEST_HEADERS
            .iter()
            .any(|skip| name.eq_ignore_ascii_case(skip))
        {
            continue;
        }
        if let (Ok(key), Ok(val)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            map.append(key, val);
        }
    }
    let agent = concat!("xdownloader/", env!("CARGO_PKG_VERSION"));
    map.entry(USER_AGENT)
        .or_insert(HeaderValue::from_static(agent));
    map.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    map
}

fn redirect_location(response: &Response<Incoming>) -> Option<String> {
    let is_redir = matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308);
    let location = response.headers().get(LOCATION)?;
    is_redir.then(|| String::from_utf8_lossy(location.as_bytes()).into_owned())
}

fn check_status(status: StatusCode, headers: &HeaderMap) -> Result<(), SourceError> {
    match status.as_u16() {
        200..=299 => Ok(()),
        401 | 403 => Err(SourceError::Permanent(Failure::new("media.sign_in"))),
        404 | 410 => Err(SourceError::Permanent(Failure::new("source.missing"))),
        429 | 503 => Err(SourceError::Transient {
            reason: xd_core::source::TransientReason::Interrupted,
            retry_after_secs: headers
                .get(RETRY_AFTER)
                .and_then(|val| val.to_str().ok())
                .and_then(|text| text.trim().parse::<u64>().ok()),
        }),
        code => Err(SourceError::Permanent(
            Failure::new("source.refused").with("status", code),
        )),
    }
}

async fn read_body(
    mut body: Incoming,
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>, SourceError> {
    let work = async {
        let mut collected = Vec::new();
        while collected.len() < limit {
            let Some(frame) = body.frame().await else {
                break;
            };
            let frame = frame.map_err(|_| interrupted())?;
            if let Ok(chunk) = frame.into_data() {
                let take = chunk.len().min(limit - collected.len());
                collected.extend_from_slice(&chunk[..take]);
            }
        }
        Ok(collected)
    };
    timeout_at(deadline, work)
        .await
        .map_err(|_| unreachable())?
}

fn unreachable() -> SourceError {
    SourceError::Permanent(Failure::new("source.unreachable"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_headers_for_page_strips_secrets_cross_origin() {
        let origin_a = Url::parse("https://album.example/p1").expect("a");
        let same = Url::parse("https://album.example/p2").expect("same");
        let other = Url::parse("https://cdn.example/p2").expect("other");
        let headers = vec![
            ("Cookie".into(), "sid=1".into()),
            ("Authorization".into(), "Bearer tok".into()),
            ("Proxy-Authorization".into(), "Basic abc".into()),
            ("Accept-Language".into(), "en".into()),
        ];
        assert_eq!(headers_for_page(&origin_a, &same, &headers), headers);
        assert_eq!(
            headers_for_page(&origin_a, &other, &headers),
            vec![("Accept-Language".into(), "en".into())]
        );
    }

    #[test]
    fn test_resolve_http_url_rejects_malformed_join() {
        let base = Url::parse("https://album.example/p1").expect("base");
        assert_eq!(resolve_http_url("http://[::1", &base), None);
    }

    #[test]
    fn test_parse_uri_and_proxy_extension() {
        let err = parse_uri("not a valid uri").expect_err("invalid uri");
        assert_eq!(format!("{err:?}"), format!("{:?}", bad_link()));
        let url = Url::parse("https://album.example/p1").expect("url");
        let proxy = Proxy {
            kind: xd_net_kit::ProxyKind::Http,
            host: Some("127.0.0.1".into()),
            port: Some(8080),
            pac_url: None,
            credential: None,
            bypass: Vec::new(),
        };
        let req = build_get_request(&url, &[], Purpose::User, Some(&proxy)).expect("req");
        assert!(req.extensions().get::<Proxy>().is_some());
    }
}
