//! A way to get data, and a way to find links.
use crate::{
    control::{Budget, Failure, Stop},
    lane::{Lane, Lanes},
    resume::Validator,
};
use async_trait::async_trait;
use bytes::Bytes;
use futures_core::Stream;
use std::{collections::BTreeMap, ops::Range, pin::Pin};

/// Data as it arrives.
pub type ByteStream = Pin<Box<dyn Stream<Item = Result<Bytes, SourceError>> + Send>>;
/// Why a source stopped.
#[derive(Debug)]
pub enum SourceError {
    /// Worth another try.
    Transient {
        /// Waiting time the server asked for.
        retry_after_secs: Option<u64>,
    },
    /// The file on the server is not the one that was started: `source.changed`.
    Changed,
    /// The site wants a sign-in: `source.sign_in`.
    AuthRequired,
    /// Trying again does not help.
    Permanent(Failure),
}

/// Who chose the address. It decides which addresses may be reached.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Purpose {
    /// The user: everything is allowed, also the home network.
    #[default]
    User,
    /// A page, feed, plugin, satellite or AI: private addresses are refused.
    Page,
}

/// Whether a request header carries credentials or session data that must stay hidden from views
/// and be stripped once the download finishes.
#[must_use]
pub fn is_secret_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("cookie") || name.eq_ignore_ascii_case("authorization")
}

/// Everything the browser or the user gave with the link.
///
/// Its debug text shows only the host, so a log never holds a cookie, a token or a body.
#[derive(Clone)]
pub struct Request {
    /// Full address. May contain a token: never log it.
    pub link: String,
    /// `GET` unless a form was sent.
    pub method: String,
    /// Page the link was found on.
    pub page: Option<String>,
    /// Headers of the browser, cookies included.
    pub headers: Vec<(String, String)>,
    /// Body of a form.
    pub body: Option<Bytes>,
    /// Reference for [`crate::control::Secrets::open`].
    pub credential: Option<String>,
    /// Who chose the address.
    pub purpose: Purpose,
    /// Choices that belong to a module, keyed by its id. The core carries them unread.
    pub options: BTreeMap<String, serde_json::Value>,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            link: String::new(),
            method: "GET".into(),
            page: None,
            headers: vec![],
            body: None,
            credential: None,
            purpose: Purpose::User,
            options: BTreeMap::new(),
        }
    }
}
impl Request {
    /// Scheme and host, the only part that may be shown in a log.
    pub fn site(&self) -> &str {
        let after = self.link.find("://").map_or(0, |i| i + 3);
        let rest = &self.link[after..];
        let host = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
        host.rsplit('@').next().unwrap_or(host)
    }
}
impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Request")
            .field("site", &self.site())
            .field("method", &self.method)
            .field("headers", &self.headers.len())
            .finish_non_exhaustive()
    }
}
/// How well a source fits a link. The best fit wins, whatever the order of the modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// Cannot load it.
    No,
    /// Can load any link of this kind, for example every `https` link.
    Generic,
    /// Made for this link, for example a playlist.
    Exact,
}

/// One file behind a link.
pub struct Item {
    /// Suggested name, not yet cleaned.
    pub name: String,
    /// `None` when the server does not tell it.
    pub size: Option<u64>,
    /// Version of the file.
    pub validator: Option<Validator>,
    /// Date the server gives, Unix time in milliseconds.
    pub modified: Option<i64>,
    /// Kind the server gives, for example `text/html`; an unexpected page is found with it.
    pub content_type: Option<String>,
    /// Published checksums: `sha256` and its hexadecimal value.
    pub digests: Vec<(String, String)>,
    /// Other addresses of the same file.
    pub mirrors: Vec<Request>,
}
/// One link may be one file, a torrent with many, or one file on many mirrors.
pub struct Probe {
    /// Files, in the order of the source.
    pub items: Vec<Item>,
    /// The server can send parts.
    pub resumable: bool,
}
/// Kind of a found link; it decides the next dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoundKind {
    /// Can be downloaded.
    File,
    /// A picture.
    Image,
    /// Video or sound with a choice of quality.
    Media,
    /// Another page or list.
    Page,
}
/// A link a resolver found.
#[derive(Clone, Debug)]
pub struct Found {
    /// How to load it.
    pub request: Request,
    /// Name shown in the list.
    pub name: String,
    /// `None` when unknown.
    pub size: Option<u64>,
    /// What it is.
    pub kind: FoundKind,
}

/// Turns a page or a listing into links: playlist, GitHub release, `Index of`, site plugin.
#[async_trait]
pub trait Resolver: Send + Sync {
    /// Stable id.
    fn id(&self) -> &str;
    /// Whether it understands this page.
    fn fit(&self, req: &Request) -> Fit;
    /// Reads the page and returns what is on it. Downloads nothing.
    async fn expand(&self, req: &Request, lane: &dyn Lane) -> Result<Vec<Found>, SourceError>;
}
/// A way to get data: HTTP, FTP, torrent.
#[async_trait]
pub trait Source: Send + Sync {
    /// Stable id.
    fn id(&self) -> &str;
    /// Whether it can load this link.
    fn fit(&self, req: &Request) -> Fit;
    /// Asks for name, size and version without loading the file.
    async fn probe(&self, req: &Request, lane: &dyn Lane) -> Result<Probe, SourceError>;
    /// Who plans the parts.
    fn transfer(&self) -> Transfer<'_>;
}
/// Who plans the parts of a file.
pub enum Transfer<'a> {
    /// The core asks for ranges.
    Ranged(&'a dyn RangedSource),
    /// The source runs its own transfer.
    Managed(&'a dyn ManagedSource),
}
/// What the server really answered.
pub struct Opened {
    /// The data.
    pub stream: ByteStream,
    /// First byte that arrives. Different from the wanted one: the server ignored the range.
    pub start: u64,
    /// Full size the server told.
    pub size: Option<u64>,
    /// Version it sent.
    pub validator: Option<Validator>,
}
/// A source that can send any range.
#[async_trait]
pub trait RangedSource: Send + Sync {
    /// Sends exactly `range` (end exclusive). Returns `Changed` when the version differs from `item.validator`.
    async fn open(
        &self,
        req: &Request,
        item: &Item,
        range: Range<u64>,
        lane: &dyn Lane,
    ) -> Result<Opened, SourceError>;
}
/// What the core lends to a source that runs its own transfer.
#[async_trait]
pub trait Workspace: Send + Sync {
    /// Writes data of one item.
    async fn write_at(&self, item: usize, offset: u64, data: Bytes) -> Result<(), SourceError>;
    /// A torrent reads back what it wrote, to check pieces and to share them.
    async fn read_at(&self, item: usize, offset: u64, len: u32) -> Result<Bytes, SourceError>;
    /// The file is whole, although the source may go on, for example to share it.
    async fn finished(&self, item: usize) -> Result<(), SourceError>;
    /// Saves what the source needs to continue.
    async fn save_state(&self, version: u32, state: Bytes) -> Result<(), SourceError>;
}
/// Everything a managed source gets.
pub struct Managed<'a> {
    /// Files.
    pub ws: &'a dyn Workspace,
    /// Ask before every read.
    pub budget: &'a dyn Budget,
    /// When to end.
    pub stop: Stop,
    /// What `save_state` stored last.
    pub saved: Option<(u32, Bytes)>,
}
/// A source that runs its own transfer: torrent, live video.
#[async_trait]
pub trait ManagedSource: Send + Sync {
    /// Runs until everything is loaded or `stop` says so.
    async fn run(
        &self,
        req: &Request,
        lanes: &dyn Lanes,
        cx: Managed<'_>,
    ) -> Result<(), SourceError>;
}
