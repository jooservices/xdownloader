//! WebDAV source (Nextcloud, NAS): a folder is listed with `PROPFIND`, a file is loaded as an
//! ordinary HTTP link. `webdav` and `webdavs` become `http` and `https`, and the source of HTTP
//! does the rest.

mod folder;
mod multistatus;

pub use multistatus::read_multistatus;

use async_trait::async_trait;
use std::{ops::Range, sync::Arc};
use url::Url;
use xd_core::{
    control::Failure,
    lane::Lane,
    source::{Fit, Item, Opened, Probe, RangedSource, Request, Source, SourceError, Transfer},
};
use xd_net_kit::{Client, ListedEntry, Listing};

/// Loads the files of a WebDAV server through the source of HTTP and lists its folders.
pub struct WebDav {
    http: Arc<dyn Source>,
    client: Client,
    ranged: Ranging,
}

impl WebDav {
    /// `http` loads the files; `client` sends the `PROPFIND` of a listing.
    pub fn new(http: Arc<dyn Source>, client: Client) -> Self {
        Self {
            ranged: Ranging {
                http: Arc::clone(&http),
            },
            http,
            client,
        }
    }
}

/// The same request with `http` or `https` in place of `webdav` or `webdavs`, and its address;
/// any other link stays as it is.
fn plain(req: &Request) -> Result<(Request, Url), SourceError> {
    let url = Url::parse(&req.link).map_err(refused)?;
    let link = [("webdav://", "http://"), ("webdavs://", "https://")]
        .iter()
        .find_map(|(from, to)| {
            url.as_str()
                .strip_prefix(from)
                .map(|rest| format!("{to}{rest}"))
        })
        .unwrap_or_else(|| req.link.clone());
    let url = Url::parse(&link).map_err(refused)?;
    Ok((
        Request {
            link,
            ..req.clone()
        },
        url,
    ))
}

fn refused(_: url::ParseError) -> SourceError {
    SourceError::Permanent(Failure::new("source.bad_link"))
}

#[async_trait]
impl Source for WebDav {
    fn id(&self) -> &str {
        "webdav"
    }

    fn fit(&self, req: &Request) -> Fit {
        match Url::parse(&req.link) {
            Ok(url) if matches!(url.scheme(), "webdav" | "webdavs") => Fit::Exact,
            _ => Fit::No,
        }
    }

    async fn probe(&self, req: &Request, lane: &dyn Lane) -> Result<Probe, SourceError> {
        self.http.probe(&plain(req)?.0, lane).await
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(&self.ranged)
    }
}

/// The ranges of HTTP, asked for the plain address of the link.
struct Ranging {
    http: Arc<dyn Source>,
}

#[async_trait]
impl RangedSource for Ranging {
    async fn open(
        &self,
        req: &Request,
        item: &Item,
        range: Range<u64>,
        lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        match self.http.transfer() {
            Transfer::Ranged(ranged) => ranged.open(&plain(req)?.0, item, range, lane).await,
            Transfer::Managed(_) => Err(SourceError::Permanent(Failure::new("source.bad_link"))),
        }
    }
}

#[async_trait]
impl Listing for WebDav {
    async fn list(
        &self,
        at: &Request,
        path: &str,
        after: Option<&str>,
        lane: &dyn Lane,
    ) -> Result<(Vec<ListedEntry>, Option<String>), SourceError> {
        let (request, base) = plain(at)?;
        let entries = folder::entries(&self.client, &request, &base, path, lane).await?;
        Ok(xd_net_kit::page(entries, after))
    }
}
