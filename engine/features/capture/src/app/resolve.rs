//! Resolving pages into lists of downloadable files and keeping results for one hour.

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::future::join_all;
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::header::{
    ACCEPT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HeaderName, HeaderValue, LOCATION, USER_AGENT,
};
use hyper::{HeaderMap, Method, Request as HttpRequest, Response, StatusCode, Uri};
use serde::Serialize;
use tokio::sync::Semaphore;
use tokio::time::{Instant, timeout_at};
use url::Url;
use utoipa::ToSchema;
use xd_core::control::Failure;
use xd_core::lane::Lane;
use xd_core::names::System;
use xd_core::source::{Fit, Found, FoundKind, Purpose, Request, Resolver, SourceError};
use xd_net_kit::{Client, Proxy, bad_link, interrupted, next_hop, proxy_of};
use xd_tool_kit::fits::{Arch, best_fit, current_arch, current_system};

use crate::domain::links::{MAX_LINKS, kind_from_content_type, name_from_url, page_links};
use crate::schema::{failure_or_null, number, text};

/// Maximum HTML bytes read from a single page (5 MB).
pub const MAX_HTML_BYTES: usize = 5 * 1_000_000;
/// Maximum image preview bytes served for a single resolved entry (5 MB).
pub const MAX_PREVIEW_BYTES: usize = 5 * 1_000_000;
/// Maximum number of links without a size that are probed with `HEAD`.
pub const MAX_HEAD_PROBES: usize = 200;
/// Maximum concurrent `HEAD` probes per page.
pub const HEAD_CONCURRENCY: usize = 8;
/// Total time limit for resolving one page.
pub const RESOLVE_TIMEOUT: Duration = Duration::from_secs(30);
/// Time limit for fetching one image preview.
pub const PREVIEW_TIMEOUT: Duration = Duration::from_secs(15);
/// How long a finished resolution stays available.
pub const KEEP_FOR: Duration = Duration::from_secs(3_600);

const SKIPPED_HEADERS: [&str; 5] = [
    "host",
    "connection",
    "content-length",
    "transfer-encoding",
    "accept-encoding",
];

/// State of a resolution task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ResolutionState {
    /// Still fetching or probing links.
    Running,
    /// Finished with items.
    Done,
    /// Ended with a coded failure.
    Failed,
}

/// API representation of [`FoundKind`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    /// Downloadable file.
    File,
    /// Picture.
    Image,
    /// Audio or video.
    Media,
    /// Another page.
    Page,
}

impl From<FoundKind> for ItemKind {
    fn from(kind: FoundKind) -> Self {
        match kind {
            FoundKind::File => Self::File,
            FoundKind::Image => Self::Image,
            FoundKind::Media => Self::Media,
            FoundKind::Page => Self::Page,
        }
    }
}

/// API representation of a failure on a resolution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct FailureView {
    /// Stable error code.
    pub code: String,
    /// Values for client formatting.
    pub values: BTreeMap<String, String>,
}

impl From<Failure> for FailureView {
    fn from(failure: Failure) -> Self {
        Self {
            code: failure.code,
            values: failure.values,
        }
    }
}

/// One resolved item returned by `/resolutions`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct FoundItem {
    /// Display name.
    pub name: String,
    /// Absolute address.
    pub link: String,
    /// Size in bytes when known.
    #[schema(schema_with = number)]
    pub size: Option<u64>,
    /// What kind of resource this is.
    pub kind: ItemKind,
    /// Release version when known.
    #[schema(schema_with = text)]
    pub version: Option<String>,
    /// Platform label when known.
    #[schema(schema_with = text)]
    pub platform: Option<String>,
    /// True for at most one item per page: the best package for this computer.
    pub fits: bool,
    /// Whether this item is a checksum file.
    pub checksum: bool,
    /// Media height in pixels.
    #[schema(schema_with = number)]
    pub height: Option<u64>,
    /// Media codec.
    #[schema(schema_with = text)]
    pub codec: Option<String>,
    /// Language code.
    #[schema(schema_with = text)]
    pub language: Option<String>,
    /// Frames per second.
    #[schema(schema_with = number)]
    pub fps: Option<u64>,
    /// Duration in seconds.
    #[schema(schema_with = number)]
    pub seconds: Option<u64>,
    /// Author or publisher.
    #[schema(schema_with = text)]
    pub author: Option<String>,
    /// Available audio tracks.
    pub audio: Vec<String>,
    /// Available subtitle tracks.
    pub subtitles: Vec<String>,
    /// Playlist index.
    #[schema(schema_with = number)]
    pub index: Option<u64>,
    /// Reason when skipped or flagged.
    #[schema(schema_with = text)]
    pub reason: Option<String>,
    /// Release timestamp (RFC 3339).
    #[schema(schema_with = text)]
    pub released_at: Option<String>,
    /// Whether this is a prerelease.
    pub prerelease: bool,
    /// Required memory in bytes.
    #[schema(schema_with = number)]
    pub memory_bytes: Option<u64>,
}

impl FoundItem {
    fn from_found(found: Found, fits: bool) -> Self {
        Self {
            name: found.name,
            link: found.request.link,
            size: found.size,
            kind: found.kind.into(),
            version: None,
            platform: None,
            fits,
            checksum: false,
            height: None,
            codec: None,
            language: None,
            fps: None,
            seconds: None,
            author: None,
            audio: Vec::new(),
            subtitles: Vec::new(),
            index: None,
            reason: None,
            released_at: None,
            prerelease: false,
            memory_bytes: None,
        }
    }
}

/// Resolution resource returned by `POST /resolutions` and `GET /resolutions/{id}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Resolution {
    /// Stable resolution id (`res_...`).
    pub id: String,
    /// Current state of the task.
    pub state: ResolutionState,
    /// Page title when available.
    #[schema(schema_with = text)]
    pub title: Option<String>,
    /// The page the files were found on (no user info, no fragment).
    #[schema(schema_with = text)]
    pub page_url: Option<String>,
    /// Resolved items.
    pub items: Vec<FoundItem>,
    /// Coded failure when `state` is `failed`.
    #[schema(schema_with = failure_or_null)]
    pub failure: Option<FailureView>,
}

/// Key of [`Request::options`] that carries the page the browser has.
const PAGE_OPTION: &str = "page";

/// Marks `request` as a page the browser already has: the resolver reads `html` instead of
/// fetching `request.link`, which stays the base of its relative links.
#[must_use]
pub fn with_html(mut request: Request, html: &str) -> Request {
    request
        .options
        .insert(PAGE_OPTION.to_owned(), serde_json::json!({ "html": html }));
    request
}

/// Key of [`Request::options`] that asks for the scripts of the page to run first.
pub const JAVASCRIPT_OPTION: &str = "javascript";

/// Marks `request` as a page that needs its scripts: the resolver with the id `javascript` reads
/// it (when the engine has one) and the static scan of today does not.
#[must_use]
pub fn with_javascript(mut request: Request) -> Request {
    request
        .options
        .insert(JAVASCRIPT_OPTION.to_owned(), serde_json::Value::Bool(true));
    request
}

/// Whether the scripts of the page are asked to run.
#[must_use]
pub fn wants_javascript(request: &Request) -> bool {
    request.options.get(JAVASCRIPT_OPTION) == Some(&serde_json::Value::Bool(true))
}

fn posted_html(request: &Request) -> Option<&str> {
    request.options.get(PAGE_OPTION)?.get("html")?.as_str()
}

/// Resolves an HTML page into its links, pictures, and media sources, probing sizes with `HEAD`.
#[derive(Clone, Copy, Debug, Default)]
pub struct PageResolver;

impl PageResolver {
    /// Resolves `req` using the provided `net-kit` `client` and `lane`.
    ///
    /// # Errors
    /// Returns a coded [`SourceError`] if the page cannot be loaded within the time limit.
    pub async fn expand_with(
        client: &Client,
        req: &Request,
        lane: &dyn Lane,
    ) -> Result<Vec<Found>, SourceError> {
        let deadline = Instant::now() + RESOLVE_TIMEOUT;
        let initial_url = parse_http_url(&req.link)?;
        let proxy = proxy_of(req).map_err(SourceError::Permanent)?;
        if let Some(html) = posted_html(req) {
            return Ok(read_page(
                client,
                lane,
                (&initial_url, &initial_url),
                req,
                proxy.as_ref(),
                html,
                deadline,
            )
            .await);
        }
        let fetched = fetch_with(
            client,
            lane,
            FetchPlan {
                start: &initial_url,
                method: Method::GET,
                headers: &req.headers,
                purpose: req.purpose,
                proxy: proxy.as_ref(),
                deadline,
            },
        )
        .await?;
        check_status(fetched.response.status())?;
        if !is_html(fetched.response.headers()) {
            return Ok(vec![direct_found(
                &fetched.url,
                fetched.response.headers(),
                req.purpose,
            )]);
        }
        let body = read_limited(fetched.response.into_body(), MAX_HTML_BYTES, deadline).await?;
        let html = String::from_utf8_lossy(&body);
        Ok(read_page(
            client,
            lane,
            (&fetched.url, &initial_url),
            req,
            proxy.as_ref(),
            &html,
            deadline,
        )
        .await)
    }
}

/// Lists the links of `html` and probes the sizes that are not known. `pages` is the address the
/// page ended at (the base of its relative links) and the one it was asked for (its origin).
async fn read_page(
    client: &Client,
    lane: &dyn Lane,
    pages: (&Url, &Url),
    req: &Request,
    proxy: Option<&Proxy>,
    html: &str,
    deadline: Instant,
) -> Vec<Found> {
    let (base, asked) = pages;
    let (page_title, mut items) = page_links(html, base);
    probe_sizes(client, lane, asked, req, proxy, &mut items, deadline).await;
    attach_title(&mut items, page_title);
    items
}

#[async_trait]
impl Resolver for PageResolver {
    fn id(&self) -> &str {
        "page"
    }

    fn fit(&self, req: &Request) -> Fit {
        match Url::parse(&req.link) {
            Ok(url) if matches!(url.scheme(), "http" | "https") => Fit::Generic,
            _ => Fit::No,
        }
    }

    async fn expand(&self, req: &Request, lane: &dyn Lane) -> Result<Vec<Found>, SourceError> {
        Self::expand_with(system_client(), req, lane).await
    }
}

pub(crate) fn system_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(Client::system)
}

pub(crate) fn parse_http_url(link: &str) -> Result<Url, SourceError> {
    let url = Url::parse(link).map_err(|_| bad_link())?;
    if matches!(url.scheme(), "http" | "https") {
        Ok(url)
    } else {
        Err(bad_link())
    }
}

pub(crate) struct Fetched {
    pub(crate) response: Response<Incoming>,
    url: Url,
}

pub(crate) struct FetchPlan<'a> {
    pub(crate) start: &'a Url,
    pub(crate) method: Method,
    pub(crate) headers: &'a [(String, String)],
    pub(crate) purpose: Purpose,
    pub(crate) proxy: Option<&'a Proxy>,
    pub(crate) deadline: Instant,
}

pub(crate) async fn fetch_chain(
    client: &Client,
    lane: &dyn Lane,
    start: &Url,
    method: Method,
    initial_headers: &[(String, String)],
    initial_purpose: Purpose,
    deadline: Instant,
) -> Result<Fetched, SourceError> {
    fetch_with(
        client,
        lane,
        FetchPlan {
            start,
            method,
            headers: initial_headers,
            purpose: initial_purpose,
            proxy: None,
            deadline,
        },
    )
    .await
}

pub(crate) async fn fetch_with(
    client: &Client,
    lane: &dyn Lane,
    plan: FetchPlan<'_>,
) -> Result<Fetched, SourceError> {
    let mut url = plan.start.clone();
    let mut headers = plan.headers.to_vec();
    let mut purpose = plan.purpose;
    let mut hop = 0_u8;
    loop {
        let built = build_http_request(&url, plan.method.clone(), &headers, purpose, plan.proxy)?;
        let response = timeout_at(plan.deadline, client.send(lane, built))
            .await
            .map_err(|_| unreachable())??;
        let Some(location) = redirect_target(&response) else {
            return Ok(Fetched { response, url });
        };
        let (next_url, next_headers) =
            next_hop(&url, &location, &headers, hop).map_err(SourceError::Permanent)?;
        if next_url.origin() != plan.start.origin() {
            purpose = Purpose::Page;
        }
        url = next_url;
        headers = next_headers;
        hop += 1;
    }
}

fn build_http_request(
    url: &Url,
    method: Method,
    headers: &[(String, String)],
    purpose: Purpose,
    proxy: Option<&Proxy>,
) -> Result<HttpRequest<Bytes>, SourceError> {
    let uri = clean_uri(url).parse::<Uri>().map_err(|_| bad_link())?;
    let mut request = HttpRequest::new(Bytes::new());
    *request.method_mut() = method;
    *request.uri_mut() = uri;
    *request.headers_mut() = build_headers(headers);
    request.extensions_mut().insert(purpose);
    if let Some(proxy) = proxy {
        request.extensions_mut().insert(proxy.clone());
    }
    Ok(request)
}

fn clean_uri(url: &Url) -> String {
    let port = url.port().map_or_else(String::new, |p| format!(":{p}"));
    let query = url.query().map_or_else(String::new, |q| format!("?{q}"));
    format!(
        "{}://{}{port}{}{query}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.path()
    )
}

fn build_headers(raw: &[(String, String)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (name, value) in raw {
        if SKIPPED_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            continue;
        }
        if let (Ok(k), Ok(v)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            map.append(k, v);
        }
    }
    let agent = concat!("xdownloader/", env!("CARGO_PKG_VERSION"));
    map.entry(USER_AGENT)
        .or_insert(HeaderValue::from_static(agent));
    map.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    map
}

fn redirect_target(response: &Response<Incoming>) -> Option<String> {
    let is_redirect = matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308);
    let location = response.headers().get(LOCATION)?;
    is_redirect.then(|| String::from_utf8_lossy(location.as_bytes()).into_owned())
}

fn check_status(status: StatusCode) -> Result<(), SourceError> {
    match status.as_u16() {
        200..=299 => Ok(()),
        401 => Err(SourceError::AuthRequired),
        404 | 410 => Err(SourceError::Permanent(Failure::new("source.missing"))),
        429 | 503 => Err(SourceError::Transient {
            reason: xd_core::source::TransientReason::ServerBusy,
            retry_after_secs: None,
        }),
        code => Err(SourceError::Permanent(
            Failure::new("source.refused").with("status", code),
        )),
    }
}

fn is_html(headers: &HeaderMap) -> bool {
    let Some(raw) = headers.get(CONTENT_TYPE) else {
        return true;
    };
    let mime = String::from_utf8_lossy(raw.as_bytes())
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    mime.is_empty() || mime == "text/html" || mime == "application/xhtml+xml"
}

fn content_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn direct_found(url: &Url, headers: &HeaderMap, purpose: Purpose) -> Found {
    let ct = headers
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok());
    Found {
        request: Request {
            link: url.as_str().to_owned(),
            purpose,
            ..Request::default()
        },
        name: name_from_url(url),
        size: content_length(headers),
        kind: kind_from_content_type(ct, url),
    }
}

pub(crate) async fn read_limited(
    mut body: Incoming,
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>, SourceError> {
    let read = async {
        let mut out = Vec::new();
        while out.len() < limit {
            let Some(frame) = body.frame().await else {
                break;
            };
            let frame = frame.map_err(|_| interrupted())?;
            if let Ok(chunk) = frame.into_data() {
                let take = chunk.len().min(limit - out.len());
                out.extend_from_slice(&chunk[..take]);
            }
        }
        Ok(out)
    };
    timeout_at(deadline, read)
        .await
        .map_err(|_| unreachable())?
}

async fn probe_sizes(
    client: &Client,
    lane: &dyn Lane,
    page_origin: &Url,
    req: &Request,
    proxy: Option<&Proxy>,
    items: &mut [Found],
    deadline: Instant,
) {
    let targets: Vec<(usize, String)> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.size.is_none())
        .take(MAX_HEAD_PROBES)
        .map(|(index, item)| (index, item.request.link.clone()))
        .collect();
    let permits = &Semaphore::new(HEAD_CONCURRENCY);
    let results = join_all(targets.into_iter().map(|(index, link)| async move {
        let _guard = permits.acquire().await;
        let size = head_size(client, lane, page_origin, req, proxy, &link, deadline).await;
        (index, size)
    }))
    .await;
    for (index, size) in results {
        if size.is_some() {
            items[index].size = size;
        }
    }
}

async fn head_size(
    client: &Client,
    lane: &dyn Lane,
    page_origin: &Url,
    req: &Request,
    proxy: Option<&Proxy>,
    link: &str,
    deadline: Instant,
) -> Option<u64> {
    let url = Url::parse(link).ok()?;
    let same_origin = url.origin() == page_origin.origin();
    let purpose = if req.purpose == Purpose::User && same_origin {
        Purpose::User
    } else {
        Purpose::Page
    };
    let headers = head_headers(&req.headers, same_origin);
    let fetched = fetch_with(
        client,
        lane,
        FetchPlan {
            start: &url,
            method: Method::HEAD,
            headers: &headers,
            purpose,
            proxy,
            deadline,
        },
    )
    .await
    .ok()?;
    if !fetched.response.status().is_success() {
        return None;
    }
    content_length(fetched.response.headers())
}

fn head_headers(raw: &[(String, String)], same_origin: bool) -> Vec<(String, String)> {
    if same_origin {
        return raw.to_vec();
    }
    raw.iter()
        .filter(|(name, _)| !is_private_header(name))
        .cloned()
        .collect()
}

fn is_private_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("cookie")
        || name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("proxy-authorization")
}

fn attach_title(items: &mut [Found], page_title: Option<String>) {
    if let (Some(title), Some(first)) = (page_title, items.first_mut()) {
        first
            .request
            .options
            .insert("page".to_owned(), serde_json::json!({ "title": title }));
    }
}

fn extract_title(items: &[Found]) -> Option<String> {
    items
        .first()?
        .request
        .options
        .get("page")?
        .get("title")?
        .as_str()
        .map(str::to_owned)
}

fn unreachable() -> SourceError {
    SourceError::Permanent(Failure::new("source.unreachable"))
}

pub(crate) fn failure_of(error: SourceError) -> Failure {
    match error {
        SourceError::Permanent(failure) => failure,
        SourceError::AuthRequired => Failure::new("source.sign_in"),
        SourceError::Changed => Failure::new("source.changed"),
        SourceError::Transient { .. } => Failure::new("source.unreachable"),
    }
}

/// Fetched image preview served same-origin by the engine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    /// Sanitized raster `image/*` MIME type.
    pub content_type: String,
    /// Raw image bytes (at most [`MAX_PREVIEW_BYTES`]).
    pub body: Vec<u8>,
}

/// Reasons a resolved entry cannot be previewed.
#[derive(Debug)]
pub enum PreviewError {
    /// The resolution id is unknown or expired.
    MissingResolution,
    /// The entry index does not exist in this resolution.
    MissingEntry,
    /// The entry is not an image or the server did not return a safe raster image.
    NotImage,
    /// The image exceeds [`MAX_PREVIEW_BYTES`].
    TooLarge,
    /// Fetching the resolved entry failed upstream.
    Upstream(SourceError),
}

/// What a resolution was made with and what a download of its files needs: the page as referrer
/// and the request headers. The headers are never part of [`Resolution`], so no view shows them.
#[derive(Clone)]
pub struct Context {
    /// The page the files were found on.
    pub page_url: Option<String>,
    headers: Vec<(String, String)>,
    purpose: Purpose,
    proxy: Result<Option<Proxy>, Failure>,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            page_url: None,
            headers: Vec::new(),
            purpose: Purpose::Page,
            proxy: Ok(None),
        }
    }
}

impl Context {
    fn of(requests: &[Request]) -> Self {
        let first = requests.first();
        Self {
            page_url: first.and_then(|request| shown(&request.link)),
            headers: first
                .map(|request| request.headers.clone())
                .unwrap_or_default(),
            purpose: first.map_or(Purpose::Page, |request| request.purpose),
            proxy: first.map_or(Ok(None), proxy_of),
        }
    }

    /// The headers for a download of `link`: all of them on the origin of the page, and on any
    /// other origin without `Cookie` and `Authorization` (they stay on the page's site). The page
    /// is the `Referer`, unless the headers name one.
    #[must_use]
    pub fn headers_for(&self, link: &str) -> Vec<(String, String)> {
        let same = match (self.page_url.as_deref().map(Url::parse), Url::parse(link)) {
            (Some(Ok(page)), Ok(target)) => page.origin() == target.origin(),
            _ => false,
        };
        let mut headers = head_headers(&self.headers, same);
        let named = headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("referer"));
        if let (Some(page), false) = (&self.page_url, named) {
            headers.push(("Referer".to_owned(), page.clone()));
        }
        headers
    }
}

/// The address as it may be shown: without user info and fragment.
fn shown(link: &str) -> Option<String> {
    let mut url = Url::parse(link).ok()?;
    url.set_fragment(None);
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(url.into())
}

struct Stored {
    context: Context,
    resolution: Resolution,
    purposes: Vec<Purpose>,
    updated_at: Instant,
}

struct PreviewTarget {
    link: String,
    context: Context,
    entry_purpose: Purpose,
}

/// Runs page resolutions in the background and keeps their answers for one hour.
pub struct Resolutions {
    resolvers: Arc<[Arc<dyn Resolver>]>,
    lane: Arc<dyn Lane>,
    system: System,
    arch: Arch,
    entries: Arc<Mutex<HashMap<String, Stored>>>,
}

impl Resolutions {
    /// Creates a resolution runner backed by `resolvers` over `lane`.
    pub fn new(resolvers: Vec<Arc<dyn Resolver>>, lane: Arc<dyn Lane>) -> Self {
        Self {
            resolvers: Arc::from(resolvers),
            lane,
            system: current_system(),
            arch: current_arch(),
            entries: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Whether a resolver with this id runs in this engine.
    #[must_use]
    pub fn has(&self, id: &str) -> bool {
        self.resolvers.iter().any(|resolver| resolver.id() == id)
    }

    /// Overrides the target `(system, arch)` used to mark `fits`.
    #[must_use]
    pub fn with_host(mut self, system: System, arch: Arch) -> Self {
        self.system = system;
        self.arch = arch;
        self
    }

    /// Starts resolving `requests` asynchronously and returns the initial `running` resource.
    pub fn start(&self, requests: Vec<Request>) -> Resolution {
        let now = Instant::now();
        let id = new_id();
        let context = Context::of(&requests);
        let initial = Resolution {
            id: id.clone(),
            state: ResolutionState::Running,
            title: None,
            page_url: context.page_url.clone(),
            items: Vec::new(),
            failure: None,
        };
        {
            let mut guard = lock(&self.entries);
            prune(&mut guard, now);
            guard.insert(
                id.clone(),
                Stored {
                    context: context.clone(),
                    resolution: initial.clone(),
                    purposes: Vec::new(),
                    updated_at: now,
                },
            );
        }
        let resolvers = Arc::clone(&self.resolvers);
        let lane = Arc::clone(&self.lane);
        let entries = Arc::clone(&self.entries);
        let (system, arch) = (self.system, self.arch);
        tokio::spawn(async move {
            let (mut finished, purposes) =
                run_requests(&id, &resolvers, lane.as_ref(), requests, system, arch).await;
            finished.page_url.clone_from(&context.page_url);
            let mut guard = lock(&entries);
            guard.insert(
                id,
                Stored {
                    context,
                    resolution: finished,
                    purposes,
                    updated_at: Instant::now(),
                },
            );
        });
        initial
    }

    /// What downloads of the files of resolution `id` need (page and headers), `None` when it is
    /// missing or expired.
    #[must_use]
    pub fn context(&self, id: &str) -> Option<Context> {
        let mut guard = lock(&self.entries);
        prune(&mut guard, Instant::now());
        guard.get(id).map(|stored| stored.context.clone())
    }

    /// Looks up a resolution by id, returning `None` if missing or expired.
    #[must_use]
    pub fn get(&self, id: &str) -> Option<Resolution> {
        let mut guard = lock(&self.entries);
        prune(&mut guard, Instant::now());
        guard.get(id).map(|stored| stored.resolution.clone())
    }

    /// Fetches only the resolved image entry `index` of resolution `id` over the same lane, proxy
    /// and header rules, enforcing [`MAX_PREVIEW_BYTES`] and a safe raster `image/*` content type.
    ///
    /// # Errors
    /// Returns [`PreviewError`] when the resolution or entry does not exist, the entry or response
    /// is not a safe image, the image exceeds [`MAX_PREVIEW_BYTES`], or upstream fetching fails.
    pub async fn preview(&self, id: &str, index: usize) -> Result<Preview, PreviewError> {
        let target = self.preview_target(id, index)?;
        let proxy = target
            .context
            .proxy
            .clone()
            .map_err(|failure| PreviewError::Upstream(SourceError::Permanent(failure)))?;
        let url = parse_http_url(&target.link).map_err(PreviewError::Upstream)?;
        let headers = target.context.headers_for(&target.link);
        let purpose = preview_purpose(&target.context, &url, target.entry_purpose);
        let deadline = Instant::now() + PREVIEW_TIMEOUT;
        let fetched = fetch_with(
            system_client(),
            self.lane.as_ref(),
            FetchPlan {
                start: &url,
                method: Method::GET,
                headers: &headers,
                purpose,
                proxy: proxy.as_ref(),
                deadline,
            },
        )
        .await
        .map_err(PreviewError::Upstream)?;
        check_status(fetched.response.status()).map_err(PreviewError::Upstream)?;
        let content_type =
            preview_mime(fetched.response.headers()).ok_or(PreviewError::NotImage)?;
        if content_length(fetched.response.headers())
            .is_some_and(|len| len > MAX_PREVIEW_BYTES as u64)
        {
            return Err(PreviewError::TooLarge);
        }
        let body = read_bounded(fetched.response.into_body(), MAX_PREVIEW_BYTES, deadline).await?;
        Ok(Preview { content_type, body })
    }

    fn preview_target(&self, id: &str, index: usize) -> Result<PreviewTarget, PreviewError> {
        let mut guard = lock(&self.entries);
        prune(&mut guard, Instant::now());
        let stored = guard.get(id).ok_or(PreviewError::MissingResolution)?;
        let item = stored
            .resolution
            .items
            .get(index)
            .ok_or(PreviewError::MissingEntry)?;
        if item.kind != ItemKind::Image {
            return Err(PreviewError::NotImage);
        }
        Ok(PreviewTarget {
            link: item.link.clone(),
            context: stored.context.clone(),
            entry_purpose: stored.purposes.get(index).copied().unwrap_or(Purpose::Page),
        })
    }
}

fn preview_purpose(context: &Context, url: &Url, entry_purpose: Purpose) -> Purpose {
    let same = context
        .page_url
        .as_deref()
        .and_then(|page| Url::parse(page).ok())
        .is_some_and(|page| page.origin() == url.origin());
    if entry_purpose == Purpose::User || (context.purpose == Purpose::User && same) {
        Purpose::User
    } else {
        Purpose::Page
    }
}

fn preview_mime(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(CONTENT_TYPE)?.to_str().ok()?;
    let mime = raw.split(';').next()?.trim().to_ascii_lowercase();
    let valid = mime.starts_with("image/")
        && mime != "image/svg+xml"
        && mime.len() > "image/".len()
        && mime
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/+-.".contains(&byte));
    valid.then_some(mime)
}

async fn read_bounded(
    mut body: Incoming,
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>, PreviewError> {
    let read = async {
        let mut out = Vec::new();
        while let Some(frame) = body.frame().await {
            let frame = frame.map_err(|_| PreviewError::Upstream(interrupted()))?;
            if let Ok(chunk) = frame.into_data() {
                if out.len().saturating_add(chunk.len()) > limit {
                    return Err(PreviewError::TooLarge);
                }
                out.extend_from_slice(&chunk);
            }
        }
        Ok(out)
    };
    timeout_at(deadline, read)
        .await
        .map_err(|_| PreviewError::Upstream(unreachable()))?
}

async fn run_requests(
    id: &str,
    resolvers: &[Arc<dyn Resolver>],
    lane: &dyn Lane,
    requests: Vec<Request>,
    system: System,
    arch: Arch,
) -> (Resolution, Vec<Purpose>) {
    let mut seen = HashSet::new();
    let mut collected = Vec::new();
    let mut title = None;
    for req in &requests {
        let Some(resolver) = best_resolver(resolvers, req) else {
            return (failed(id, Failure::new("source.unsupported")), Vec::new());
        };
        let found = match resolver.expand(req, lane).await {
            Ok(items) => items,
            Err(error) => return (failed(id, failure_of(error)), Vec::new()),
        };
        if title.is_none() {
            title = extract_title(&found);
        }
        merge_items(found, &mut seen, &mut collected);
    }
    let names: Vec<&str> = collected.iter().map(|f| f.name.as_str()).collect();
    let best = best_fit(&names, system, arch);
    let purposes: Vec<Purpose> = collected
        .iter()
        .map(|found| found.request.purpose)
        .collect();
    let items = collected
        .into_iter()
        .enumerate()
        .map(|(idx, found)| FoundItem::from_found(found, best == Some(idx)))
        .collect();
    (
        Resolution {
            id: id.to_owned(),
            state: ResolutionState::Done,
            title,
            page_url: None,
            items,
            failure: None,
        },
        purposes,
    )
}

fn best_resolver<'a>(
    resolvers: &'a [Arc<dyn Resolver>],
    request: &Request,
) -> Option<&'a dyn Resolver> {
    resolvers
        .iter()
        .map(|resolver| (resolver.fit(request), resolver))
        .filter(|(fit, _)| *fit != Fit::No)
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.id().cmp(a.1.id())))
        .map(|(_, resolver)| resolver.as_ref())
}

fn merge_items(found: Vec<Found>, seen: &mut HashSet<String>, out: &mut Vec<Found>) {
    for item in found {
        if out.len() >= MAX_LINKS {
            break;
        }
        if seen.insert(item.request.link.clone()) {
            out.push(item);
        }
    }
}

fn failed(id: &str, failure: Failure) -> Resolution {
    Resolution {
        id: id.to_owned(),
        state: ResolutionState::Failed,
        title: None,
        page_url: None,
        items: Vec::new(),
        failure: Some(failure.into()),
    }
}

fn prune(entries: &mut HashMap<String, Stored>, now: Instant) {
    entries.retain(|_, stored| {
        stored.resolution.state == ResolutionState::Running
            || now.duration_since(stored.updated_at) < KEEP_FOR
    });
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn new_id() -> String {
    let part = || RandomState::new().build_hasher().finish();
    format!("res_{:016x}{:010x}", part(), part() & 0xff_ffff_ffff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttling_statuses_are_server_busy() {
        for status in [
            StatusCode::TOO_MANY_REQUESTS,
            StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert!(matches!(
                check_status(status),
                Err(SourceError::Transient {
                    reason: xd_core::source::TransientReason::ServerBusy,
                    retry_after_secs: None,
                })
            ));
        }
    }
}
