//! Reading of feeds (RSS 2.0 and Atom) and the choice of the entries that are new.

use std::collections::HashSet;

use feed_rs::model::{Entry, Link};
use feed_rs::parser::Builder;

/// One entry of a feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedItem {
    /// The guid of the entry, else its link.
    pub id: String,
    /// The title; empty when the entry has none.
    pub title: String,
    /// The page of the entry.
    pub link: String,
    /// The file of the entry (podcast, video), when there is one.
    pub enclosure: Option<String>,
    /// When it was published or updated, in milliseconds since 1970 (UTC).
    pub at: Option<i64>,
}

/// What can go wrong when a feed is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedError {
    /// The text is neither RSS nor Atom.
    NotAFeed,
}

const ENCLOSURE: &str = "enclosure";

fn is_enclosure(link: &Link) -> bool {
    link.rel.as_deref() == Some(ENCLOSURE)
}

fn enclosure(entry: &Entry) -> Option<String> {
    entry
        .media
        .iter()
        .flat_map(|media| &media.content)
        .find_map(|content| content.url.as_ref().map(ToString::to_string))
        .or_else(|| {
            entry
                .links
                .iter()
                .find(|link| is_enclosure(link))
                .map(|link| link.href.clone())
        })
}

/// An entry without a link is no item: there is nothing to open.
fn item(entry: &Entry) -> Option<FeedItem> {
    let link = entry.links.iter().find(|link| !is_enclosure(link))?;
    Some(FeedItem {
        id: entry.id.clone(),
        title: entry
            .title
            .as_ref()
            .map(|text| text.content.clone())
            .unwrap_or_default(),
        link: link.href.clone(),
        enclosure: enclosure(entry),
        at: entry
            .published
            .as_ref()
            .or(entry.updated.as_ref())
            .map(|time| time.timestamp().as_millisecond()),
    })
}

/// Reads RSS 2.0 or Atom. An entry without a link is left out; the others are returned in the
/// order of the feed. A missing guid is replaced by the first link.
///
/// # Errors
/// [`FeedError::NotAFeed`] when the text is no feed.
pub fn parse(xml: &str) -> Result<Vec<FeedItem>, FeedError> {
    let parser = Builder::new()
        .id_generator(|links, _title, _uri| {
            links
                .first()
                .map(|link| link.href.clone())
                .unwrap_or_default()
        })
        .build();
    let feed = parser
        .parse(xml.as_bytes())
        .map_err(|_| FeedError::NotAFeed)?;
    Ok(feed.entries.iter().filter_map(item).collect())
}

/// The items whose id is not in `seen`, in the order of `items`.
#[must_use]
pub fn unseen<'a>(items: &'a [FeedItem], seen: &HashSet<String>) -> Vec<&'a FeedItem> {
    items
        .iter()
        .filter(|item| !seen.contains(&item.id))
        .collect()
}
