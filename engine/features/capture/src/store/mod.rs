//! The tables `capture_item` and `capture_fallback`.
use std::collections::{BTreeMap, BTreeSet};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use xd_core::control::{Desired, Event, New, Plan, Target};
use xd_core::source::Request;
use xd_net_kit::BROWSER_LIKE_OPTION;
use xd_store_kit::{Migration, Pool, StoreError, append};

use crate::domain::capture::{Capture, State};
use crate::domain::challenge::HUMAN_CHECK;
use crate::domain::fallback::{Try, full_request};
use crate::domain::policy::{CapturePolicy, Policy, policy_changed_event};
use crate::domain::rules::Stored;

/// The name of the module and the prefix of its tables.
pub const MODULE: &str = "capture";

pub(crate) const MIGRATIONS: [Migration; 4] = [
    Migration {
        module: MODULE,
        version: 1,
        sql: "CREATE TABLE capture_item(id TEXT PRIMARY KEY, key TEXT, state TEXT, \
              download_id TEXT, reason TEXT, at INTEGER); \
              CREATE INDEX capture_item_key ON capture_item(key, at)",
    },
    Migration {
        module: MODULE,
        version: 2,
        sql: "CREATE TABLE capture_fallback(\
              capture_id TEXT PRIMARY KEY REFERENCES capture_item(id) ON DELETE CASCADE, \
              tried TEXT NOT NULL DEFAULT '', \
              pending TEXT, \
              retry_json TEXT); \
              CREATE INDEX capture_item_download ON capture_item(download_id)",
    },
    Migration {
        module: MODULE,
        version: 3,
        sql: "CREATE TABLE capture_policy(\
              id INTEGER PRIMARY KEY CHECK (id = 1), \
              policy_json TEXT NOT NULL, \
              revision INTEGER NOT NULL)",
    },
    Migration {
        module: MODULE,
        version: 4,
        sql: "CREATE TABLE capture_rules(\
              id INTEGER PRIMARY KEY CHECK (id = 1), \
              sequence INTEGER NOT NULL, \
              body BLOB NOT NULL, \
              signature TEXT NOT NULL); \
              CREATE TABLE capture_rules_revoked(key_id TEXT PRIMARY KEY)",
    },
];

/// What the table says about a key.
pub(crate) enum Claim {
    /// Nobody asked within the window: the row is new.
    Fresh,
    /// The same click is known.
    Again(Capture),
}

/// Everything needed to retry a capture with all browser headers or return its link.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct RetryData {
    pub(crate) link: String,
    method: String,
    page: Option<String>,
    headers: Vec<(String, String)>,
    body: Option<String>,
    options: BTreeMap<String, serde_json::Value>,
    target: Target,
    owner: String,
    by: String,
}

impl RetryData {
    pub(crate) fn from_new(new: &New) -> Self {
        Self {
            link: new.request.link.clone(),
            method: new.request.method.clone(),
            page: new.request.page.clone(),
            headers: new.request.headers.clone(),
            body: new.request.body.as_ref().map(|b| STANDARD.encode(b)),
            options: new.request.options.clone(),
            target: new.target.clone(),
            owner: new.owner.clone(),
            by: new.by.clone(),
        }
    }

    /// The new download of the way `way`. The way `BrowserLike` asks for the connection of a
    /// browser on top of the full headers; every other option, the proxy too, stays.
    pub(crate) fn into_full_new(self, way: Try) -> Result<New, StoreError> {
        let body = self
            .body
            .map(|text| {
                STANDARD
                    .decode(text)
                    .map(Bytes::from)
                    .map_err(|error| StoreError::Damaged(error.to_string()))
            })
            .transpose()?;
        let mut options = self.options;
        if way == Try::BrowserLike {
            options.insert(BROWSER_LIKE_OPTION.to_owned(), serde_json::json!(true));
        }
        let request = full_request(
            Request {
                link: self.link,
                method: self.method,
                page: self.page,
                headers: Vec::new(),
                body,
                options,
                ..Request::default()
            },
            &self.headers,
        );
        Ok(New {
            request,
            target: self.target,
            desired: Desired::Running,
            owner: self.owner,
            by: self.by,
            group: None,
            plan: Plan::default(),
        })
    }
}

/// Recorded fallback attempts, any in-flight retry claim, and original browser request data.
pub(crate) struct FallbackState {
    pub(crate) tried: Vec<Try>,
    pub(crate) pending: Option<Try>,
    pub(crate) retry: Option<RetryData>,
}

fn encode_json<T: Serialize>(value: &T) -> Result<String, StoreError> {
    serde_json::to_string(value).map_err(|error| StoreError::Sql(error.to_string()))
}

fn format_tried(tried: &[Try]) -> String {
    tried
        .iter()
        .map(|way| way.name())
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_try(name: &str) -> Result<Try, StoreError> {
    Try::of(name).ok_or_else(|| StoreError::Damaged(format!("capture_fallback has try {name}")))
}

fn parse_tried(text: &str) -> Result<Vec<Try>, StoreError> {
    if text.is_empty() {
        return Ok(Vec::new());
    }
    text.split(',').map(parse_try).collect()
}

fn row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, String, Option<String>, Option<String>)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}

fn capture(found: (String, String, Option<String>, Option<String>)) -> Result<Capture, StoreError> {
    let (id, state, download_id, reason) = found;
    let state = State::of(&state)
        .ok_or_else(|| StoreError::Damaged(format!("capture_item has the state {state}")))?;
    Ok(Capture {
        id,
        state,
        download_id,
        reason,
    })
}

const COLUMNS: &str = "id, state, download_id, reason";

/// The click that has this key and is not older than `since`, or a new row with `id`. Looking and
/// writing are one transaction, so two clicks at once make one row.
pub(crate) async fn claim(
    pool: &Pool,
    key: &str,
    id: &str,
    now: i64,
    since: i64,
) -> Result<Claim, StoreError> {
    let (key, id) = (key.to_owned(), id.to_owned());
    pool.write(move |tx| {
        let known = tx
            .query_row(
                &format!("SELECT {COLUMNS} FROM capture_item WHERE key = ?1 AND at > ?2 ORDER BY at DESC LIMIT 1"),
                params![key, since],
                row,
            )
            .optional()?;
        if let Some(known) = known {
            return capture(known).map(Claim::Again);
        }
        tx.execute(
            "INSERT INTO capture_item(id, key, state, download_id, reason, at) \
             VALUES (?1, ?2, 'waiting', NULL, NULL, ?3)",
            params![id, key, now],
        )?;
        Ok(Claim::Fresh)
    })
    .await
}

/// The capture with this id.
pub(crate) async fn find(pool: &Pool, id: &str) -> Result<Option<Capture>, StoreError> {
    let id = id.to_owned();
    pool.read(move |db| {
        db.query_row(
            &format!("SELECT {COLUMNS} FROM capture_item WHERE id = ?1"),
            params![id],
            row,
        )
        .optional()?
        .map(capture)
        .transpose()
    })
    .await
}

/// The waiting capture currently pointing at `download_id`.
pub(crate) async fn find_by_download(
    pool: &Pool,
    download_id: &str,
) -> Result<Option<Capture>, StoreError> {
    let download_id = download_id.to_owned();
    pool.read(move |db| {
        db.query_row(
            &format!(
                "SELECT {COLUMNS} FROM capture_item WHERE download_id = ?1 AND state = 'waiting'"
            ),
            params![download_id],
            row,
        )
        .optional()?
        .map(capture)
        .transpose()
    })
    .await
}

/// Ids of every waiting capture that currently has a download attached.
pub(crate) async fn waiting_ids(pool: &Pool) -> Result<Vec<String>, StoreError> {
    pool.read(|db| {
        let mut stmt = db.prepare(
            "SELECT id FROM capture_item WHERE state = 'waiting' AND download_id IS NOT NULL",
        )?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    })
    .await
}

/// Fallback attempts, pending retry marker, and retry data stored for `capture_id`.
pub(crate) async fn fallback_state(
    pool: &Pool,
    capture_id: &str,
) -> Result<Option<FallbackState>, StoreError> {
    let id = capture_id.to_owned();
    let raw = pool
        .read(move |db| {
            db.query_row(
                "SELECT tried, pending, retry_json FROM capture_fallback WHERE capture_id = ?1",
                params![id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, Option<String>>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()
            .map_err(StoreError::from)
        })
        .await?;
    raw.map(|(tried, pending, retry_json)| {
        let tried = parse_tried(&tried)?;
        let pending = pending.as_deref().map(parse_try).transpose()?;
        let retry = retry_json
            .as_deref()
            .map(|text| {
                serde_json::from_str::<RetryData>(text)
                    .map_err(|error| StoreError::Damaged(error.to_string()))
            })
            .transpose()?;
        Ok(FallbackState {
            tried,
            pending,
            retry,
        })
    })
    .transpose()
}

/// Writes the initial answer of a capture and stores its fallback data when it is waiting.
pub(crate) async fn save_started(
    pool: &Pool,
    now: &Capture,
    retry: Option<&RetryData>,
) -> Result<(), StoreError> {
    let (id, state, download, reason) = (
        now.id.clone(),
        now.state.name(),
        now.download_id.clone(),
        now.reason.clone(),
    );
    let retry_json = retry.map(encode_json).transpose()?;
    pool.write(move |tx| {
        tx.execute(
            "UPDATE capture_item SET state = ?2, download_id = ?3, reason = ?4 WHERE id = ?1",
            params![id, state, download, reason],
        )?;
        if let Some(json) = retry_json {
            tx.execute(
                "INSERT OR REPLACE INTO capture_fallback(capture_id, tried, pending, retry_json) \
                 VALUES (?1, '', NULL, ?2)",
                params![id, json],
            )?;
        }
        Ok(())
    })
    .await
}

/// Writes the confirmed answer of a capture and forgets its stored browser headers.
pub(crate) async fn save(pool: &Pool, now: &Capture) -> Result<(), StoreError> {
    let (id, state, download, reason) = (
        now.id.clone(),
        now.state.name(),
        now.download_id.clone(),
        now.reason.clone(),
    );
    pool.write(move |tx| {
        tx.execute(
            "UPDATE capture_item SET state = ?2, download_id = ?3, reason = ?4 WHERE id = ?1",
            params![id, state, download, reason],
        )?;
        tx.execute(
            "UPDATE capture_fallback SET pending = NULL, retry_json = NULL WHERE capture_id = ?1",
            params![id],
        )?;
        Ok(())
    })
    .await
}

/// Forgets stored browser headers for a capture that will not retry.
pub(crate) async fn clear_retry(pool: &Pool, capture_id: &str) -> Result<(), StoreError> {
    let id = capture_id.to_owned();
    pool.write(move |tx| {
        tx.execute(
            "UPDATE capture_fallback SET pending = NULL, retry_json = NULL WHERE capture_id = ?1",
            params![id],
        )?;
        Ok(())
    })
    .await
}

/// Clears any stale in-flight retry claims left behind by a previous process crash so startup
/// reconciliation can recover them.
pub(crate) async fn clear_pending(pool: &Pool) -> Result<(), StoreError> {
    pool.write(|tx| {
        tx.execute(
            "UPDATE capture_fallback SET pending = NULL WHERE pending IS NOT NULL",
            [],
        )?;
        Ok(())
    })
    .await
}

/// Atomically claims an in-flight fallback retry on `(download_id, tried)` without clearing
/// `download_id`, so concurrent callers cannot double-retry and a crash remains recoverable.
pub(crate) async fn begin_retry(
    pool: &Pool,
    capture_id: &str,
    old_download_id: &str,
    prev_tried: &[Try],
    way: Try,
) -> Result<bool, StoreError> {
    let (id, old, prev, next_way) = (
        capture_id.to_owned(),
        old_download_id.to_owned(),
        format_tried(prev_tried),
        way.name(),
    );
    pool.write(move |tx| {
        let changed = tx.execute(
            "UPDATE capture_fallback SET pending = ?4 \
             WHERE capture_id = ?1 AND tried = ?3 AND pending IS NULL \
             AND EXISTS (SELECT 1 FROM capture_item \
                         WHERE id = ?1 AND state = 'waiting' AND download_id = ?2)",
            params![id, old, prev, next_way],
        )?;
        Ok(changed == 1)
    })
    .await
}

/// Atomically attaches the newly created retry download and records `tried`, conditioned on the
/// capture still waiting on `old_download_id`.
pub(crate) async fn attach_download(
    pool: &Pool,
    capture_id: &str,
    old_download_id: &str,
    new_download_id: &str,
    tried: &[Try],
) -> Result<bool, StoreError> {
    let (id, old, new_dl, tried_text) = (
        capture_id.to_owned(),
        old_download_id.to_owned(),
        new_download_id.to_owned(),
        format_tried(tried),
    );
    pool.write(move |tx| {
        let changed = tx.execute(
            "UPDATE capture_item SET download_id = ?3 \
             WHERE id = ?1 AND state = 'waiting' AND download_id = ?2",
            params![id, old, new_dl],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute(
            "UPDATE capture_fallback SET tried = ?2, pending = NULL WHERE capture_id = ?1",
            params![id, tried_text],
        )?;
        Ok(true)
    })
    .await
}

/// Marks a capture waiting on `old_download_id` as refused and clears pending/retry data when
/// creating or attaching a retry download failed.
pub(crate) async fn refuse_pending(
    pool: &Pool,
    capture_id: &str,
    old_download_id: &str,
    reason: &str,
) -> Result<(), StoreError> {
    let (id, old, reason) = (
        capture_id.to_owned(),
        old_download_id.to_owned(),
        reason.to_owned(),
    );
    pool.write(move |tx| {
        tx.execute(
            "UPDATE capture_item SET state = 'refused', download_id = NULL, reason = ?3 \
             WHERE id = ?1 AND state = 'waiting' AND download_id = ?2",
            params![id, old, reason],
        )?;
        tx.execute(
            "UPDATE capture_fallback SET pending = NULL, retry_json = NULL WHERE capture_id = ?1",
            params![id],
        )?;
        Ok(())
    })
    .await
}

/// Atomically marks the capture refused with `reason`, records `tried`, forgets retry headers, and
/// appends `event` (`capture.return`) to the outbox in the same transaction.
pub(crate) async fn finish_return(
    pool: &Pool,
    capture_id: &str,
    old_download_id: &str,
    reason: &str,
    tried: &[Try],
    event: &Event,
) -> Result<bool, StoreError> {
    let (id, old, reason, tried_text, event) = (
        capture_id.to_owned(),
        old_download_id.to_owned(),
        reason.to_owned(),
        format_tried(tried),
        event.clone(),
    );
    pool.write(move |tx| {
        let changed = tx.execute(
            "UPDATE capture_item SET state = 'refused', reason = ?3 \
             WHERE id = ?1 AND state = 'waiting' AND download_id = ?2",
            params![id, old, reason],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute(
            "UPDATE capture_fallback SET tried = ?2, pending = NULL, retry_json = NULL \
             WHERE capture_id = ?1",
            params![id, tried_text],
        )?;
        append(tx, &event)?;
        Ok(true)
    })
    .await
}

/// Atomically marks the capture receiving with the reason `source.human_check`, forgets retry
/// headers, and appends `event` (`capture.human_check`) to the outbox in the same transaction.
pub(crate) async fn finish_hold(
    pool: &Pool,
    capture_id: &str,
    download_id: &str,
    event: &Event,
) -> Result<bool, StoreError> {
    let (id, download, event) = (capture_id.to_owned(), download_id.to_owned(), event.clone());
    pool.write(move |tx| {
        let changed = tx.execute(
            "UPDATE capture_item SET state = 'receiving', reason = ?3 \
             WHERE id = ?1 AND state = 'waiting' AND download_id = ?2",
            params![id, download, HUMAN_CHECK],
        )?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute(
            "UPDATE capture_fallback SET pending = NULL, retry_json = NULL WHERE capture_id = ?1",
            params![id],
        )?;
        append(tx, &event)?;
        Ok(true)
    })
    .await
}

/// Deletes a non-receiving capture only if its `download_id` still matches `expected_download`.
/// Returns `false` when the row is gone, became `receiving`, or moved to another download.
pub(crate) async fn remove_if(
    pool: &Pool,
    id: &str,
    expected_download: Option<&str>,
) -> Result<bool, StoreError> {
    let (id, expected) = (id.to_owned(), expected_download.map(str::to_owned));
    pool.write(move |tx| {
        let changed = tx.execute(
            "DELETE FROM capture_item \
             WHERE id = ?1 AND state != 'receiving' \
             AND ((?2 IS NULL AND download_id IS NULL) OR download_id = ?2)",
            params![id, expected],
        )?;
        Ok(changed == 1)
    })
    .await
}

fn read_policy_row(conn: &rusqlite::Connection) -> Result<CapturePolicy, StoreError> {
    let row = conn
        .query_row(
            "SELECT policy_json, revision FROM capture_policy WHERE id = 1",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
        )
        .optional()?;
    let Some((json, rev)) = row else {
        return Ok(CapturePolicy::from_policy(Policy::default(), 1));
    };
    let policy: Policy =
        serde_json::from_str(&json).map_err(|error| StoreError::Damaged(error.to_string()))?;
    let revision = u64::try_from(rev)
        .ok()
        .filter(|&r| r >= 1)
        .ok_or_else(|| StoreError::Damaged(format!("capture_policy has revision {rev}")))?;
    Ok(CapturePolicy::from_policy(policy, revision))
}

/// Reads the persisted capture policy, or returns the V50 defaults at revision 1.
pub(crate) async fn load_policy(pool: &Pool) -> Result<CapturePolicy, StoreError> {
    pool.read(read_policy_row).await
}

/// Outcome of atomically updating `capture_policy`.
pub(crate) enum PolicyWrite {
    /// Updated and outbox event appended in the same transaction.
    Saved(CapturePolicy, Event),
    /// The caller's `If-Match` revision did not match the stored revision.
    Conflict,
    /// The resulting policy failed validation on this field.
    Invalid(&'static str),
}

/// Atomically checks `expected` revision, transforms the stored policy, persists it, and appends
/// `capture.policy_changed` to the outbox in the same transaction.
pub(crate) async fn save_policy(
    pool: &Pool,
    expected: u64,
    apply: impl FnOnce(Policy) -> Result<Policy, &'static str> + Send + 'static,
) -> Result<PolicyWrite, StoreError> {
    pool.write(move |tx| {
        let current = read_policy_row(tx)?;
        if current.revision != expected {
            return Ok(PolicyWrite::Conflict);
        }
        let next = match apply(current.into_policy()) {
            Ok(policy) => policy,
            Err(field) => return Ok(PolicyWrite::Invalid(field)),
        };
        let next_revision = expected.saturating_add(1);
        let json = encode_json(&next)?;
        let rev_i64 = i64::try_from(next_revision)
            .map_err(|_| StoreError::Damaged("revision overflow".to_owned()))?;
        tx.execute(
            "INSERT OR REPLACE INTO capture_policy(id, policy_json, revision) \
             VALUES (1, ?1, ?2)",
            params![json, rev_i64],
        )?;
        let shown = CapturePolicy::from_policy(next, next_revision);
        let event = policy_changed_event(&shown);
        append(tx, &event)?;
        Ok(PolicyWrite::Saved(shown, event))
    })
    .await
}

/// The last good rule file and the keys that are revoked.
pub(crate) struct RuleRow {
    pub(crate) stored: Stored,
    pub(crate) signature: String,
}

fn read_rules(conn: &rusqlite::Connection) -> Result<RuleRow, StoreError> {
    let row = conn
        .query_row(
            "SELECT sequence, body, signature FROM capture_rules WHERE id = 1",
            [],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            },
        )
        .optional()?;
    let mut statement = conn.prepare("SELECT key_id FROM capture_rules_revoked")?;
    let revoked = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<BTreeSet<_>, _>>()?;
    let (sequence, body, signature) = match row {
        Some((sequence, body, signature)) => (u64::try_from(sequence).ok(), body, signature),
        None => (None, Vec::new(), String::new()),
    };
    Ok(RuleRow {
        stored: Stored {
            sequence,
            body,
            revoked,
        },
        signature,
    })
}

/// What the tables `capture_rules` and `capture_rules_revoked` hold.
pub(crate) async fn load_rules(pool: &Pool) -> Result<RuleRow, StoreError> {
    pool.read(read_rules).await
}

/// The file in use, in one transaction: its bytes, its signature, its sequence and the new revoked ids.
pub(crate) async fn save_rules(
    pool: &Pool,
    sequence: u64,
    body: Vec<u8>,
    signature: String,
    revoked: Vec<String>,
) -> Result<(), StoreError> {
    let sequence = i64::try_from(sequence).map_err(|e| StoreError::Damaged(e.to_string()))?;
    pool.write(move |tx| {
        tx.execute(
            "INSERT OR REPLACE INTO capture_rules(id, sequence, body, signature) VALUES (1, ?1, ?2, ?3)",
            params![sequence, body, signature],
        )?;
        for id in revoked {
            tx.execute(
                "INSERT OR IGNORE INTO capture_rules_revoked(key_id) VALUES (?1)",
                params![id],
            )?;
        }
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BadSerialize;

    impl Serialize for BadSerialize {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("cannot encode"))
        }
    }

    #[test]
    fn encode_json_propagates_serialization_error() {
        let error = encode_json(&BadSerialize).unwrap_err();
        assert_eq!(error.code(), "store.failed");
    }

    fn retry_data() -> RetryData {
        let mut options = BTreeMap::new();
        options.insert(
            "proxy".to_owned(),
            serde_json::json!({"type": "http", "host": "p.test", "port": 8080}),
        );
        RetryData {
            link: "https://a.test/f".to_owned(),
            method: "GET".to_owned(),
            page: Some("https://a.test/".to_owned()),
            headers: vec![("X-Test".to_owned(), "1".to_owned())],
            body: None,
            options,
            target: Target::default(),
            owner: "u".to_owned(),
            by: "b".to_owned(),
        }
    }

    #[test]
    fn the_browser_like_way_keeps_the_proxy_and_adds_the_option_ac2() {
        let new = retry_data().into_full_new(Try::BrowserLike).unwrap();
        assert_eq!(
            new.request.options.get(BROWSER_LIKE_OPTION),
            Some(&serde_json::json!(true))
        );
        assert!(new.request.options.contains_key("proxy"));
        assert!(new.request.headers.iter().any(|(name, _)| name == "X-Test"));
    }

    #[test]
    fn the_full_headers_way_has_no_browser_like_option_ac2() {
        let new = retry_data().into_full_new(Try::FullHeaders).unwrap();
        assert!(!new.request.options.contains_key(BROWSER_LIKE_OPTION));
        assert!(new.request.options.contains_key("proxy"));
    }
}
