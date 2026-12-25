//! Categories: finished files go to the folder of the category that fits their site and ending.
//!
//! [`choose`] is the pure rule; [`Categories`] is the [`Placer`] that the core asks when the user
//! did not choose a folder.

use std::cmp::Reverse;
use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::Serialize;
use serde_json::json;
use utoipa::ToSchema;
use xd_core::control::{Event, Events, New, Target};
use xd_core::module::Placer;
use xd_core::source::Item;
use xd_platform_files::DiskFiles;
use xd_store_kit::Pool;

use crate::category_store;
use crate::domain::pattern::{Words, expand};

/// The code of the log line and the event for a category whose folder is gone.
pub const FOLDER_MISSING: &str = "category.folder_missing";

/// One category as it is stored and shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct CategoryRow {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub sites: Vec<String>,
    pub root: String,
    pub pattern: String,
    pub position: u32,
}

/// The ending of a name in lower case, without the dot; empty when there is none.
#[must_use]
pub fn ending(name: &str) -> String {
    name.rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, end)| end.to_lowercase())
        .unwrap_or_default()
}

/// The host of a link in lower case, without user, port or path.
#[must_use]
pub fn host_of(link: &str) -> String {
    let rest = link.split_once("://").map_or(link, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    let host = host.split_once(':').map_or(host, |(name, _)| name);
    host.to_lowercase()
}

/// A site rule fits the host itself and every host below it.
fn on_site(host: &str, rule: &str) -> bool {
    let rule = rule.to_lowercase();
    host == rule || host.ends_with(&format!(".{rule}"))
}

/// 3 site and ending, 2 site, 1 ending, 0 a category without any rule; `None` does not fit.
fn score(row: &CategoryRow, end: &str, host: &str) -> Option<u8> {
    if row.sites.is_empty() && row.extensions.is_empty() {
        return Some(0);
    }
    let site = row.sites.iter().any(|rule| on_site(host, rule));
    let ends = row.extensions.iter().any(|rule| rule.to_lowercase() == end);
    match (site, ends) {
        (true, true) => Some(3),
        (true, false) => Some(2),
        (false, true) => Some(1),
        (false, false) => None,
    }
}

/// The category that fits best: site and ending, then site, then ending; equal: the smaller
/// position. A category without rules fits everything, but worse than any other.
#[must_use]
pub fn choose<'a>(name: &str, site: &str, all: &'a [CategoryRow]) -> Option<&'a CategoryRow> {
    let (end, host) = (ending(name), site.to_lowercase());
    all.iter()
        .filter_map(|row| score(row, &end, &host).map(|points| (points, row)))
        .min_by_key(|(points, row)| (Reverse(*points), row.position))
        .map(|(_, row)| row)
}

/// What the categories need to know about the time.
#[async_trait]
pub trait Clock: Send + Sync {
    /// The time zone of the module schedule.
    async fn zone(&self) -> TimeZone;
    /// Now, as Unix time in milliseconds.
    fn now(&self) -> i64;
}

/// The categories of the user, as a [`Placer`].
pub struct Categories {
    pool: Pool,
    files: Arc<DiskFiles>,
    events: Events,
    clock: Arc<dyn Clock>,
}

impl Categories {
    #[must_use]
    pub fn new(pool: Pool, files: Arc<DiskFiles>, events: Events, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            files,
            events,
            clock,
        }
    }

    /// Is the folder `root` still allowed and on the disk?
    fn present(&self, root: &str) -> bool {
        self.files
            .roots()
            .iter()
            .any(|(id, path)| id == root && path.is_dir())
    }

    /// The user is told through the log and through an event for the Web UI.
    fn missing(&self, row: &CategoryRow) {
        tracing::warn!(code = FOLDER_MISSING, category = %row.id, "category folder is missing");
        self.events
            .0
            .send(Event::Module {
                name: FOLDER_MISSING.to_owned(),
                version: 1,
                subject: row.id.clone(),
                data: json!({ "root": row.root }),
            })
            .ok();
    }

    async fn words(&self, name: &str, site: &str, kind: &str) -> Words {
        let zone = self.clock.zone().await;
        let now = Timestamp::from_millisecond(self.clock.now()).unwrap_or(Timestamp::UNIX_EPOCH);
        let date = zone.to_datetime(now).date();
        Words {
            kind: kind.to_owned(),
            year: format!("{:04}", date.year()),
            month: format!("{:02}", date.month()),
            site: site.to_owned(),
            name: name.to_owned(),
        }
    }
}

#[async_trait]
impl Placer for Categories {
    /// `None` when the user chose a folder, nothing fits, or the folder of the category is gone
    /// (the user is told); the core then uses the default folder.
    async fn place(&self, new: &New, item: &Item) -> Option<Target> {
        if !new.target.folder.is_empty() {
            return None;
        }
        let rows = category_store::all(&self.pool).await.unwrap_or_default();
        let site = host_of(&new.request.link);
        let row = choose(&item.name, &site, &rows)?;
        if !self.present(&row.root) {
            self.missing(row);
            return None;
        }
        let words = self.words(&item.name, &site, &row.name).await;
        let folder = expand(&row.pattern, &words).ok()?;
        Some(Target {
            root: row.root.clone(),
            folder,
            name: None,
        })
    }
}
