//! Files that were deleted outside the app are shown as gone, and old entries can leave the list.
//!
//! The check looks at every finished download: when its allowed folder is there and the file is
//! not, the file is `Gone`; when the folder itself is not there (a disk that is not connected), the
//! file is `DiskAway` and nothing is claimed. The answer is stored in `library_presence`, and a
//! change is told as `Changed` in the same transaction. Expiry only names the entries; the files
//! are never touched.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::{OptionalExtension, params};
use serde_json::Value;
use tokio::sync::watch;
use xd_core::control::{Event, Snapshot};
use xd_platform_files::DiskFiles;
use xd_store_kit::{Pool, StoreError, append};

/// The least time between two checks, in milliseconds.
pub const TIDY_EVERY: i64 = 5 * 60 * 1000;

/// Milliseconds in a day.
const DAY: i64 = 86_400_000;

/// Is the file of a finished download still there?
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// The file is at its place.
    Here,
    /// Its folder is there and the file is not.
    Gone,
    /// The folder itself is not there, for example a disk that is not connected.
    DiskAway,
}

impl Presence {
    /// The word of the API.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Here => "here",
            Self::Gone => "gone",
            Self::DiskAway => "disk_away",
        }
    }

    /// The value of a word; a word that is not known is `Here`.
    #[must_use]
    pub fn parse(word: &str) -> Self {
        match word {
            "gone" => Self::Gone,
            "disk_away" => Self::DiskAway,
            _ => Self::Here,
        }
    }
}

/// A finished file of the library, as the check sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// Id of the download the file belongs to.
    pub id: String,
    /// Where the file is.
    pub path: PathBuf,
    /// The allowed folder it lies in.
    pub root: String,
    /// Its size in bytes.
    pub size: u64,
    /// When it was finished, in milliseconds since 1970.
    pub finished_at: i64,
    /// Its SHA-256, when it is known.
    pub sha256: Option<[u8; 32]>,
}

/// What the check finds for one file. A folder that is not there decides first: nothing is known
/// about the files in it.
#[must_use]
pub const fn presence(_record: &Record, root_is_there: bool, exists: bool) -> Presence {
    match (root_is_there, exists) {
        (false, _) => Presence::DiskAway,
        (true, true) => Presence::Here,
        (true, false) => Presence::Gone,
    }
}

/// Ids of the entries that were finished more than `days` ago. 0 days means never.
#[must_use]
pub fn expired(records: &[Record], days: u16, now: i64) -> Vec<String> {
    if days == 0 {
        return Vec::new();
    }
    let longest = i64::from(days) * DAY;
    records
        .iter()
        .filter(|record| now.saturating_sub(record.finished_at) > longest)
        .map(|record| record.id.clone())
        .collect()
}

/// The stored presence of a download and its `library_presence` fallback finish time (used for
/// downloads completed before completion times were recorded on the download row). A download that
/// was never checked is `Here` without a time.
///
/// # Errors
/// The error of the store.
pub async fn presence_of(
    pool: &Pool,
    download_id: &str,
) -> Result<(Presence, Option<i64>), StoreError> {
    let id = download_id.to_owned();
    let found = pool.read(move |db| stored_row(db, &id)).await?;
    Ok(found.map_or((Presence::Here, None), |(word, at)| {
        (Presence::parse(&word), Some(at))
    }))
}

fn stored_row(db: &rusqlite::Connection, id: &str) -> Result<Option<(String, i64)>, StoreError> {
    db.query_row(
        "SELECT presence, finished_at FROM library_presence WHERE download_id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .map_err(StoreError::from)
}

/// The check of the finished files.
pub struct Tidy {
    pool: Pool,
    files: Arc<DiskFiles>,
    settings: watch::Receiver<Value>,
    last: Mutex<Option<i64>>,
}

impl Tidy {
    /// `settings` is the value of the settings of the library module.
    #[must_use]
    pub fn new(pool: Pool, files: Arc<DiskFiles>, settings: watch::Receiver<Value>) -> Self {
        Self {
            pool,
            files,
            settings,
            last: Mutex::new(None),
        }
    }

    /// True when a check may start now, and then no other may for [`TIDY_EVERY`].
    pub fn due(&self, now: i64) -> bool {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        if last.is_some_and(|before| now.saturating_sub(before) < TIDY_EVERY) {
            return false;
        }
        *last = Some(now);
        true
    }

    /// How many days a finished entry stays in the list; 0, also for a wrong value, is for ever.
    #[must_use]
    pub fn days(&self) -> u16 {
        self.settings
            .borrow()
            .get("remove_after_days")
            .and_then(Value::as_u64)
            .and_then(|days| u16::try_from(days).ok())
            .unwrap_or(0)
    }

    /// Looks at the file of every finished download, stores what it finds and tells `Changed` for
    /// each one that is not what it was. Returns the records, so the caller can ask [`expired`].
    ///
    /// Uses `library_presence.finished_at` (or `now` on the first check) as the finish time; prefer
    /// [`Self::check_with`] when completion times from the download store are available.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn check(&self, items: &[Snapshot], now: i64) -> Result<Vec<Record>, StoreError> {
        self.check_with(items, &HashMap::new(), now).await
    }

    /// Like [`Self::check`], using each download's recorded completion time from `finished_at`
    /// when present. For downloads completed before completion times were recorded (absent from
    /// `finished_at`), falls back to the stored `library_presence.finished_at` value, or `now` on
    /// the first check.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn check_with(
        &self,
        items: &[Snapshot],
        finished_at: &HashMap<String, i64>,
        now: i64,
    ) -> Result<Vec<Record>, StoreError> {
        let known = self.known(items).await?;
        let mut found = Vec::with_capacity(items.len());
        for item in items {
            let finished = finished_at
                .get(&item.id)
                .copied()
                .or_else(|| known.get(&item.id).map(|(_, at)| *at))
                .unwrap_or(now);
            let record = self.record_of(item, finished);
            let seen = self.look(&record).await;
            found.push((record, seen, item.revision));
        }
        let changes = found.clone();
        self.pool
            .write(move |tx| {
                for (record, seen, revision) in &changes {
                    let before = known.get(&record.id).map(|(was, _)| *was);
                    tx.execute(
                        "INSERT INTO library_presence(download_id, presence, finished_at) \
                         VALUES (?1, ?2, ?3) ON CONFLICT(download_id) DO UPDATE \
                         SET presence = ?2, finished_at = ?3",
                        params![record.id, seen.as_str(), record.finished_at],
                    )?;
                    if before.unwrap_or(Presence::Here) != *seen {
                        let event = Event::Changed {
                            id: record.id.clone(),
                            revision: *revision,
                        };
                        append(tx, &event)?;
                    }
                }
                Ok(())
            })
            .await?;
        Ok(found.into_iter().map(|(record, _, _)| record).collect())
    }

    async fn known(
        &self,
        items: &[Snapshot],
    ) -> Result<HashMap<String, (Presence, i64)>, StoreError> {
        let ids: Vec<String> = items.iter().map(|item| item.id.clone()).collect();
        self.pool
            .read(move |db| {
                let mut all = HashMap::new();
                for id in ids {
                    if let Some((word, at)) = stored_row(db, &id)? {
                        all.insert(id, (Presence::parse(&word), at));
                    }
                }
                Ok(all)
            })
            .await
    }

    fn root_path(&self, root: &str) -> Option<PathBuf> {
        self.files
            .roots()
            .into_iter()
            .find(|(id, _)| id == root)
            .map(|(_, path)| path)
    }

    fn record_of(&self, item: &Snapshot, finished_at: i64) -> Record {
        let root = self.root_path(&item.target.root).unwrap_or_default();
        let folder = item.target.folder.trim_matches('/');
        Record {
            id: item.id.clone(),
            path: root.join(folder).join(&item.name),
            root: item.target.root.clone(),
            size: item.size.unwrap_or(item.done),
            finished_at,
            sha256: None,
        }
    }

    /// An unknown allowed folder is a folder that is not there.
    async fn look(&self, record: &Record) -> Presence {
        let root_is_there = match self.root_path(&record.root) {
            Some(path) => tokio::fs::metadata(path).await.is_ok_and(|m| m.is_dir()),
            None => false,
        };
        let exists = tokio::fs::metadata(&record.path)
            .await
            .is_ok_and(|m| m.is_file());
        presence(record, root_is_there, exists)
    }
}
