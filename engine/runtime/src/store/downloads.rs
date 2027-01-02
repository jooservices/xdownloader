//! The downloads and their resume marks in the database.
//!
//! A change, its resume mark and its event are written in one transaction: either all three are
//! in the file or none of them. Tables start with `core_`.

use async_trait::async_trait;
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use xd_core::admission::Limits;
use xd_core::control::{Event, Failure, Page, Query, Snapshot, State, Target};
use xd_core::resume::Mark;
use xd_core::supervisor::Keep;
use xd_store_kit::{Migration, Pool, append, migrate, prepare, stored_events};
use xd_store_kit::{StoreError as Error, Tx};
use xd_test_kit::store_suite::{DownloadStore, StoreError};

use super::page::{Key, build, place_key, token};
use super::row::{COLUMNS, Raw, mark_of, mark_text, request_text, state_of};

const MIGRATIONS: [Migration; 7] = [
    Migration {
        module: "core",
        version: 1,
        sql: include_str!("downloads.sql"),
    },
    Migration {
        module: "core",
        version: 2,
        sql: include_str!("operations.sql"),
    },
    Migration {
        module: "core",
        version: 3,
        sql: include_str!("queues.sql"),
    },
    Migration {
        module: "core",
        version: 4,
        sql: include_str!("normal_link.sql"),
    },
    Migration {
        module: "core",
        version: 5,
        sql: include_str!("choice.sql"),
    },
    Migration {
        module: "core",
        version: 6,
        sql: include_str!("finished_at.sql"),
    },
    Migration {
        module: "core",
        version: 7,
        sql: include_str!("hosts.sql"),
    },
];

/// The downloads that wait, the downloads that run, the limits of the queues and the paused queues.
#[derive(Default)]
pub struct Turns {
    pub waiting: Vec<Snapshot>,
    /// The place the user gave to a waiting download in its queue, by id.
    pub places: BTreeMap<String, u32>,
    pub running: Vec<Snapshot>,
    pub limits: Limits,
    /// Queues that are paused: nothing new starts from them.
    pub paused_queues: BTreeSet<String>,
}

/// A queue as stored: id, files at once, files per site, paused.
type Stored = (String, i64, Option<i64>, bool);

/// The limits and paused set of the stored queues. There is no limit over all queues yet.
fn queue_rules(queues: Vec<Stored>) -> (Limits, BTreeSet<String>) {
    let mut limits = Limits {
        total: u16::MAX,
        ..Limits::default()
    };
    let mut paused_queues = BTreeSet::new();
    let files = |n: i64| u16::try_from(n).unwrap_or(u16::MAX);
    for (id, at_once, per_site, paused) in queues {
        if paused {
            paused_queues.insert(id.clone());
        }
        limits.queues.insert(id.clone(), files(at_once));
        limits.per_site.extend(per_site.map(|n| (id, files(n))));
    }
    (limits, paused_queues)
}

/// The store of downloads on the pool of the engine.
pub struct SqliteDownloads(Pool);

impl SqliteDownloads {
    /// Creates the tables of the downloads when they are missing.
    ///
    /// # Errors
    /// The error of the store, for example `store.newer`.
    pub async fn open(pool: Pool) -> Result<Self, Error> {
        prepare(&pool).await?;
        migrate(&pool, "core", &MIGRATIONS).await?;
        xd_feature_library::prepare(&pool).await?;
        rebuild_search(&pool).await?;
        rebuild_normal_links(&pool).await?;
        Ok(Self(pool))
    }

    /// Writes the download, its mark and the event in one transaction.
    ///
    /// # Errors
    /// `Full` when the disk is full, `Busy` when the file is locked; then nothing was written.
    pub async fn put(
        &self,
        s: &Snapshot,
        mark: Option<&Mark>,
        event: Option<&Event>,
    ) -> Result<(), Error> {
        let events: Vec<Event> = event.cloned().into_iter().collect();
        self.put_all(s, mark, &events).await
    }

    /// [`Self::put`] for the events of one step, all in the same transaction.
    ///
    /// # Errors
    /// The same as [`Self::put`]: then nothing was written.
    pub async fn put_all(
        &self,
        s: &Snapshot,
        mark: Option<&Mark>,
        events: &[Event],
    ) -> Result<(), Error> {
        self.put_with(s, mark, events, |_, _| Ok(())).await
    }

    /// Like [`Self::put_all`], plus `after`, which runs in the same transaction with the previous
    /// stored state of the download.
    ///
    /// # Errors
    /// The same as [`Self::put`]: then nothing was written.
    pub(crate) async fn put_with<F>(
        &self,
        s: &Snapshot,
        mark: Option<&Mark>,
        events: &[Event],
        after: F,
    ) -> Result<(), Error>
    where
        F: FnOnce(&Tx<'_>, Option<State>) -> Result<(), Error> + Send + 'static,
    {
        self.put_inner(s, mark, events, false, None, move |tx, before, _| {
            after(tx, before)
        })
        .await
    }

    /// Like [`Self::put_with`], preserving an existing row's `group_id`, `stop_queue_after`,
    /// `finished_at` and monotonic `revision` when saving supervisor transitions (the supervisor
    /// never mutates `group` or `stop_queue_after` after creation). When transitioning into
    /// [`State::Completed`], records `completed_at` as `core_download.finished_at`.
    ///
    /// # Errors
    /// The same as [`Self::put`]: then nothing was written.
    pub(crate) async fn put_from_supervisor<F>(
        &self,
        s: &Snapshot,
        mark: Option<&Mark>,
        events: &[Event],
        completed_at: Option<i64>,
        after: F,
    ) -> Result<(), Error>
    where
        F: FnOnce(&Tx<'_>, Option<State>, &Snapshot) -> Result<(), Error> + Send + 'static,
    {
        self.put_inner(s, mark, events, true, completed_at, after)
            .await
    }

    async fn put_inner<F>(
        &self,
        s: &Snapshot,
        mark: Option<&Mark>,
        events: &[Event],
        keep_patched: bool,
        completed_at: Option<i64>,
        after: F,
    ) -> Result<(), Error>
    where
        F: FnOnce(&Tx<'_>, Option<State>, &Snapshot) -> Result<(), Error> + Send + 'static,
    {
        let mut snapshot = s.clone();
        let id = s.id.clone();
        let normal_link = xd_core::dedupe::normal(&s.request.link);
        let folded = xd_feature_library::fold(&format!("{} {}", s.name, s.request.site()));
        let mark = mark.map(mark_text);
        let mut events = events.to_vec();
        self.0
            .write(move |tx| {
                let existing = read_existing(tx, &id)?;
                let previous = existing
                    .as_ref()
                    .map(|row| state_of(&row.state))
                    .transpose()?;
                let existing_finished = existing.as_ref().and_then(|row| row.finished_at);
                if keep_patched && let Some(row) = existing {
                    apply_preserved(&mut snapshot, &mut events, row);
                }
                let finished_at =
                    resolve_finished_at(existing_finished, previous, snapshot.state, completed_at);
                let row = Raw::of(&snapshot);
                tx.execute(
                    &format!(
                        "INSERT OR REPLACE INTO core_download({COLUMNS}, normal_link, finished_at) \
                         VALUES ({})",
                        marks()
                    ),
                    row.values(normal_link, finished_at),
                )?;
                tx.execute(
                    "INSERT OR REPLACE INTO library_search(download_id, folded) VALUES (?1, ?2)",
                    params![id, folded],
                )?;
                put_mark(tx, &id, mark.as_deref())?;
                events
                    .iter()
                    .try_for_each(|event| append(tx, event).map(drop))?;
                after(tx, previous, &snapshot)
            })
            .await
    }

    /// Updates `Extras.stop_queue_after` inside `request_json` and `revision` of an existing
    /// download and appends `event` in one transaction.
    ///
    /// # Errors
    /// The error of the store; then nothing was changed.
    pub(crate) async fn set_stop_queue_after(
        &self,
        id: &str,
        stop_queue_after: bool,
        revision: u64,
        event: &Event,
    ) -> Result<bool, Error> {
        let id = id.to_owned();
        let rev = i64::try_from(revision).unwrap_or(i64::MAX);
        let event = event.clone();
        self.0
            .write(move |tx| {
                let sql = format!("SELECT {COLUMNS} FROM core_download WHERE id = ?1");
                let Some(raw) = tx.query_row(&sql, params![id], Raw::read).optional()? else {
                    return Ok(false);
                };
                let mut snapshot = raw.into_snapshot()?;
                crate::http::set_stop_queue_after(&mut snapshot.request, stop_queue_after);
                let json = request_text(&snapshot.request);
                let changed = tx.execute(
                    "UPDATE core_download SET request_json = ?1, revision = ?2 WHERE id = ?3",
                    params![json, rev, id],
                )?;
                if changed > 0 {
                    append(tx, &event)?;
                }
                Ok(changed > 0)
            })
            .await
    }

    /// Updates `group_id` and `revision` of an existing download and appends `event` in one
    /// transaction.
    ///
    /// # Errors
    /// The error of the store; then nothing was changed.
    pub(crate) async fn set_group(
        &self,
        id: &str,
        group: Option<&str>,
        revision: u64,
        event: &Event,
    ) -> Result<bool, Error> {
        let id = id.to_owned();
        let group = group.map(str::to_owned);
        let rev = i64::try_from(revision).unwrap_or(i64::MAX);
        let event = event.clone();
        self.0
            .write(move |tx| {
                let changed = tx.execute(
                    "UPDATE core_download SET group_id = ?1, revision = ?2 WHERE id = ?3",
                    params![group, rev, id],
                )?;
                if changed > 0 {
                    append(tx, &event)?;
                }
                Ok(changed > 0)
            })
            .await
    }

    /// Stores where the finished file of `id` is now, and its name.
    ///
    /// # Errors
    /// The error of the store; then nothing was changed.
    pub(crate) async fn set_target(
        &self,
        id: &str,
        target: &Target,
        name: &str,
        (revision, event): (u64, &Event),
    ) -> Result<bool, Error> {
        let id = id.to_owned();
        let name = name.to_owned();
        let text = serde_json::to_string(target).map_err(|error| Error::Sql(error.to_string()))?;
        let rev = i64::try_from(revision).unwrap_or(i64::MAX);
        let event = event.clone();
        self.0
            .write(move |tx| {
                let changed = tx.execute(
                    "UPDATE core_download SET name = ?1, target_json = ?2, revision = ?3 WHERE id = ?4",
                    params![name, text, rev, id],
                )?;
                if changed > 0 {
                    let site: String = tx.query_row(
                        "SELECT site FROM core_download WHERE id = ?1",
                        params![id],
                        |row| row.get(0),
                    )?;
                    let folded = xd_feature_library::fold(&format!("{name} {site}"));
                    tx.execute(
                        "INSERT OR REPLACE INTO library_search(download_id, folded) VALUES (?1, ?2)",
                        params![id, folded],
                    )?;
                    append(tx, &event)?;
                }
                Ok(changed > 0)
            })
            .await
    }

    /// Every download with its mark, newest first.
    ///
    /// # Errors
    /// The error of the store; `Damaged` when a row cannot be understood.
    pub async fn all(&self) -> Result<Vec<(Snapshot, Option<Mark>)>, Error> {
        let sql = format!(
            "SELECT {COLUMNS}, (SELECT json FROM core_mark WHERE download_id = id) \
             FROM core_download ORDER BY added_at DESC, id"
        );
        let rows = self
            .0
            .read(move |c| {
                let mut statement = c.prepare(&sql)?;
                let rows = statement.query_map([], |r| Ok((Raw::read(r)?, r.get(20)?)))?;
                Ok(rows.collect::<Result<Vec<(Raw, Option<String>)>, _>>()?)
            })
            .await?;
        rows.into_iter()
            .map(|(raw, mark)| {
                Ok((
                    raw.into_snapshot()?,
                    mark.as_deref().map(mark_of).transpose()?,
                ))
            })
            .collect()
    }

    /// What decides which downloads start: those that wait in the order of their queues, those
    /// that run, and the limits of the queues. A queue that is paused lets nothing start.
    ///
    /// # Errors
    /// The error of the store; `Damaged` when a row cannot be understood.
    pub async fn turns(&self) -> Result<Turns, Error> {
        let rows = |state: &str| {
            let order = if state == "queued" {
                place_key()
            } else {
                "id".into()
            };
            format!(
                "SELECT {COLUMNS} FROM core_download WHERE state = '{state}' ORDER BY {order}, id"
            )
        };
        let (waiting, running) = (rows("queued"), rows("running"));
        let places = "SELECT p.download_id, p.place FROM core_queue_place p \
                      JOIN core_download d ON d.id = p.download_id \
                      AND p.queue = COALESCE(d.queue, 'main') WHERE d.state = 'queued'";
        let (waiting, running, queues, places) = self
            .0
            .read(move |c| {
                let read = |sql: &str| -> Result<Vec<Raw>, Error> {
                    let mut statement = c.prepare(sql)?;
                    let rows = statement.query_map([], Raw::read)?;
                    Ok(rows.collect::<Result<_, _>>()?)
                };
                let mut statement =
                    c.prepare("SELECT id, files_at_once, per_site, paused FROM core_queue")?;
                let queues = statement
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                let queues = queues.collect::<Result<Vec<_>, _>>()?;
                let mut statement = c.prepare(places)?;
                let places = statement
                    .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))?
                    .collect::<Result<Vec<_>, _>>()?;
                Ok((read(&waiting)?, read(&running)?, queues, places))
            })
            .await?;
        let snapshots = |raws: Vec<Raw>| {
            raws.into_iter()
                .map(Raw::into_snapshot)
                .collect::<Result<Vec<_>, _>>()
        };
        let (limits, paused_queues) = queue_rules(queues);
        Ok(Turns {
            waiting: snapshots(waiting)?,
            places: places.into_iter().collect(),
            running: snapshots(running)?,
            limits,
            paused_queues,
        })
    }

    /// One download, or `None` when there is none with this id.
    ///
    /// # Errors
    /// The error of the store; `Damaged` when the row cannot be understood.
    pub async fn one(&self, id: &str) -> Result<Option<Snapshot>, Error> {
        let sql = format!("SELECT {COLUMNS} FROM core_download WHERE id = ?1");
        let id = id.to_owned();
        let raw = self
            .0
            .read(move |c| {
                c.query_row(&sql, params![id], Raw::read)
                    .optional()
                    .map_err(Error::from)
            })
            .await?;
        raw.map(Raw::into_snapshot).transpose()
    }

    /// One page of the list; it reads only this page.
    ///
    /// # Errors
    /// The error of the store; `Damaged` when `after` is not a `next` of this store.
    pub async fn page(&self, query: &Query) -> Result<Page, Error> {
        let built = build(query)?;
        let (limit, text_key) = (built.limit, built.text_key);
        let rows = self
            .0
            .read(move |c| {
                let mut statement = c.prepare(&built.sql)?;
                let params = rusqlite::params_from_iter(built.params);
                let rows = statement.query_map(params, |r| {
                    let key = if text_key {
                        Key::Text(r.get(20)?)
                    } else {
                        Key::Number(r.get(20)?)
                    };
                    Ok((Raw::read(r)?, key))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await?;
        let mut items = rows
            .into_iter()
            .map(|(raw, key)| Ok((raw.into_snapshot()?, key)))
            .collect::<Result<Vec<_>, Error>>()?;
        let more = items.len() > limit;
        items.truncate(limit);
        let next = match items.last() {
            Some((last, key)) if more => Some(token(key, &last.id)),
            _ => None,
        };
        Ok(Page {
            items: items.into_iter().map(|(snapshot, _)| snapshot).collect(),
            next,
        })
    }

    /// Takes the download and its mark out and writes the event in the same transaction.
    ///
    /// # Errors
    /// The error of the store; then nothing was changed.
    pub async fn delete(&self, id: &str, event: &Event) -> Result<(), Error> {
        let (id, event) = (id.to_owned(), event.clone());
        self.0
            .write(move |tx| {
                tx.execute("DELETE FROM core_download WHERE id = ?1", params![id])?;
                tx.execute(
                    "DELETE FROM library_search WHERE download_id = ?1",
                    params![id],
                )?;
                tx.execute(
                    "DELETE FROM library_tag WHERE download_id = ?1",
                    params![id],
                )?;
                tx.execute(
                    "DELETE FROM library_note WHERE download_id = ?1",
                    params![id],
                )?;
                tx.execute(
                    "DELETE FROM library_result WHERE download_id = ?1",
                    params![id],
                )?;
                append(tx, &event).map(drop)
            })
            .await
    }

    /// Every stored event, oldest first.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn events(&self) -> Result<Vec<Event>, Error> {
        let all = stored_events(&self.0).await?;
        Ok(all.into_iter().map(|stored| stored.event).collect())
    }

    /// The mark of one download.
    ///
    /// # Errors
    /// `Damaged` when the mark cannot be understood.
    pub async fn mark(&self, id: &str) -> Result<Option<Mark>, Error> {
        let id = id.to_owned();
        let text = self
            .0
            .read(move |c| {
                c.query_row(
                    "SELECT json FROM core_mark WHERE download_id = ?1",
                    params![id],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(Error::from)
            })
            .await?;
        text.as_deref().map(mark_of).transpose()
    }

    /// Recorded completion times (`core_download.finished_at`) for the given download ids.
    /// Downloads without a recorded completion time are omitted.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn finished_times(&self, ids: &[String]) -> Result<HashMap<String, i64>, Error> {
        let ids = ids.to_vec();
        self.0
            .read(move |db| {
                let mut statement =
                    db.prepare("SELECT finished_at FROM core_download WHERE id = ?1")?;
                let mut found = HashMap::new();
                for id in ids {
                    let at: Option<i64> = statement
                        .query_row(params![id], |row| row.get(0))
                        .optional()?
                        .flatten();
                    if let Some(at) = at {
                        found.insert(id, at);
                    }
                }
                Ok(found)
            })
            .await
    }

    /// Id of the newest stored download whose normalised link matches `link`.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn duplicate_of(&self, link: &str) -> Result<Option<String>, Error> {
        let normal = xd_core::dedupe::normal(link);
        if normal.is_empty() {
            return Ok(None);
        }
        self.0
            .read(move |c| {
                c.query_row(
                    "SELECT id FROM core_download WHERE normal_link = ?1 \
                     ORDER BY added_at DESC, id DESC LIMIT 1",
                    params![normal],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(Error::from)
            })
            .await
    }
}

async fn rebuild_normal_links(pool: &Pool) -> Result<(), Error> {
    let rows = pool
        .read(|db| {
            let mut statement = db.prepare(
                "SELECT id, COALESCE(json_extract(request_json, '$.link'), '') \
                 FROM core_download WHERE normal_link = ''",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Error::from)
        })
        .await?;
    pool.write(move |tx| {
        for (id, link) in rows {
            let normal = xd_core::dedupe::normal(&link);
            tx.execute(
                "UPDATE core_download SET normal_link = ?1 WHERE id = ?2",
                params![normal, id],
            )?;
        }
        Ok(())
    })
    .await
}

async fn rebuild_search(pool: &Pool) -> Result<(), Error> {
    let rows = pool
        .read(|db| {
            let mut statement = db.prepare("SELECT id, name, site FROM core_download")?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Error::from)
        })
        .await?;
    pool.write(move |tx| {
        for (id, name, site) in rows {
            let folded = xd_feature_library::fold(&format!("{name} {site}"));
            tx.execute(
                "INSERT OR REPLACE INTO library_search(download_id, folded) VALUES (?1, ?2)",
                params![id, folded],
            )?;
        }
        Ok(())
    })
    .await
}

/// Recorded completion time (`core_download.finished_at`) of one download, if present.
///
/// # Errors
/// The error of the store.
pub async fn finished_at(pool: &Pool, id: &str) -> Result<Option<i64>, Error> {
    let id = id.to_owned();
    pool.read(move |db| {
        let at: Option<i64> = db
            .query_row(
                "SELECT finished_at FROM core_download WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(at)
    })
    .await
}

fn marks() -> String {
    vec!["?"; 22].join(", ")
}

fn resolve_finished_at(
    existing: Option<i64>,
    previous: Option<State>,
    state: State,
    completed_at: Option<i64>,
) -> Option<i64> {
    if existing.is_some() {
        return existing;
    }
    if state == State::Completed && previous != Some(State::Completed) {
        return completed_at;
    }
    None
}

struct Existing {
    state: String,
    group: Option<String>,
    revision: u64,
    stop_queue_after: Option<bool>,
    finished_at: Option<i64>,
}

fn read_existing(tx: &Tx<'_>, id: &str) -> Result<Option<Existing>, Error> {
    tx.query_row(
        "SELECT state, group_id, revision, \
         json_extract(request_json, '$.options.downloads.extras.stop_queue_after'), \
         finished_at \
         FROM core_download WHERE id = ?1",
        params![id],
        |r| {
            let rev: i64 = r.get(2)?;
            Ok(Existing {
                state: r.get(0)?,
                group: r.get(1)?,
                revision: u64::try_from(rev).unwrap_or(0),
                stop_queue_after: r.get(3)?,
                finished_at: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(Error::from)
}

fn apply_preserved(snapshot: &mut Snapshot, events: &mut [Event], existing: Existing) {
    snapshot.group = existing.group;
    if let Some(stop) = existing.stop_queue_after {
        crate::http::set_stop_queue_after(&mut snapshot.request, stop);
    }
    if snapshot.revision <= existing.revision {
        let next = if events.is_empty() {
            existing.revision
        } else {
            existing.revision.saturating_add(1)
        };
        snapshot.revision = next;
        for event in events {
            if let Event::Changed { revision, .. } = event {
                *revision = next;
            }
        }
    }
}

fn put_mark(tx: &Tx<'_>, id: &str, mark: Option<&str>) -> Result<(), Error> {
    let written = match mark {
        Some(json) => tx.execute(
            "INSERT OR REPLACE INTO core_mark(download_id, json) VALUES (?1, ?2)",
            params![id, json],
        ),
        None => tx.execute("DELETE FROM core_mark WHERE download_id = ?1", params![id]),
    };
    written.map(drop).map_err(Error::from)
}

/// The failure the supervisor gets when the store refuses a step.
pub(crate) fn failure_of(error: Error) -> Failure {
    Failure::new(error.code())
}

/// The error of the kit as the suite names it.
fn outward(error: Error) -> StoreError {
    match error {
        Error::Full => StoreError::Full,
        Error::Busy => StoreError::Busy,
        Error::Damaged(text) => StoreError::Damaged(text),
        Error::Newer { found, supported } => StoreError::Newer { found, supported },
        Error::UpgradeFailed(text) | Error::Sql(text) => StoreError::Sql(text),
    }
}

#[async_trait]
impl Keep for SqliteDownloads {
    async fn save(
        &self,
        download: &Snapshot,
        mark: Option<&Mark>,
        events: &[Event],
    ) -> Result<(), Failure> {
        self.put_all(download, mark, events)
            .await
            .map_err(failure_of)
    }
}

#[async_trait]
impl DownloadStore for SqliteDownloads {
    async fn save(
        &self,
        s: &Snapshot,
        mark: Option<&Mark>,
        event: Option<&Event>,
    ) -> Result<(), StoreError> {
        self.put(s, mark, event).await.map_err(outward)
    }

    async fn load(&self) -> Result<Vec<(Snapshot, Option<Mark>)>, StoreError> {
        self.all().await.map_err(outward)
    }

    async fn list(&self, query: &Query) -> Result<Page, StoreError> {
        self.page(query).await.map_err(outward)
    }

    async fn remove(&self, id: &str, event: &Event) -> Result<(), StoreError> {
        self.delete(id, event).await.map_err(outward)
    }

    async fn events(&self) -> Result<Vec<Event>, StoreError> {
        Self::events(self).await.map_err(outward)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_rules_keeps_real_limits_and_collects_paused_queues() {
        let queues = vec![
            ("main".into(), 3, Some(2), false),
            ("night".into(), 5, None, true),
        ];
        let (limits, paused) = queue_rules(queues);
        assert_eq!(limits.queues.get("main"), Some(&3));
        assert_eq!(limits.queues.get("night"), Some(&5));
        assert_eq!(limits.per_site.get("main"), Some(&2));
        assert_eq!(paused, BTreeSet::from(["night".to_owned()]));
    }

    #[test]
    fn a_refused_step_names_the_error_of_the_store() {
        assert_eq!(failure_of(Error::Busy).code, "store.busy");
        assert_eq!(failure_of(Error::Full).code, "disk.full");
    }

    #[test]
    fn every_error_of_the_kit_reaches_the_suite_with_its_meaning() {
        let all = [
            (Error::Full, StoreError::Full),
            (Error::Busy, StoreError::Busy),
            (Error::Damaged("a".into()), StoreError::Damaged("a".into())),
            (
                Error::Newer {
                    found: 3,
                    supported: 2,
                },
                StoreError::Newer {
                    found: 3,
                    supported: 2,
                },
            ),
            (
                Error::UpgradeFailed("b".into()),
                StoreError::Sql("b".into()),
            ),
            (Error::Sql("c".into()), StoreError::Sql("c".into())),
        ];
        for (kit, suite) in all {
            assert_eq!(outward(kit), suite);
        }
    }

    #[test]
    fn resolve_finished_at_records_on_transition_and_preserves_existing() {
        assert_eq!(
            resolve_finished_at(Some(10), Some(State::Completed), State::Completed, Some(99)),
            Some(10)
        );
        assert_eq!(
            resolve_finished_at(None, Some(State::Running), State::Completed, Some(20)),
            Some(20)
        );
        assert_eq!(
            resolve_finished_at(None, Some(State::Completed), State::Completed, Some(20)),
            None
        );
        assert_eq!(
            resolve_finished_at(None, Some(State::Running), State::Completed, None),
            None
        );
        assert_eq!(
            resolve_finished_at(None, Some(State::Queued), State::Running, Some(20)),
            None
        );
    }
}
