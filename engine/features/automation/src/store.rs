//! The tables `automation_webhook` and `automation_delivery`.

use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use xd_core::control::Event;
use xd_store_kit::{Pool, StoreError, StoredEvent, append};

use crate::app::webhook::event_name;

/// A receiver of events, as the API shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Webhook {
    pub id: String,
    pub url: String,
    pub events: Vec<String>,
    pub enabled: bool,
    /// The status of the last answer, `null` while there was none.
    pub last_status: Option<i64>,
}

/// A message that waits for its next try.
pub(crate) struct Due {
    pub hook: Webhook,
    pub secret_ref: String,
    pub event_id: i64,
    pub tries: i64,
}

/// What a try changed.
pub(crate) struct Tried {
    pub webhook: String,
    pub event_id: i64,
    pub tries: i64,
    /// When to try again; `None`: never.
    pub next_at: Option<i64>,
    /// The status of the answer; `None`: no answer came.
    pub status: Option<i64>,
    /// The module event that tells the end of the tries.
    pub tell: Option<Event>,
}

fn hook(json: &str) -> Result<Webhook, StoreError> {
    serde_json::from_str(json).map_err(|error| StoreError::Damaged(error.to_string()))
}

pub(crate) async fn all(pool: &Pool) -> Result<Vec<Webhook>, StoreError> {
    pool.read(|db| {
        let mut statement = db.prepare("SELECT json FROM automation_webhook ORDER BY rowid")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|json| hook(&json?)).collect()
    })
    .await
}

/// The webhook and the reference of its secret.
pub(crate) async fn one(pool: &Pool, id: &str) -> Result<Option<(Webhook, String)>, StoreError> {
    let id = id.to_owned();
    pool.read(move |db| {
        let row = db
            .query_row(
                "SELECT json, secret_ref FROM automation_webhook WHERE id = ?1",
                params![id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        row.map(|(json, secret)| hook(&json).map(|found| (found, secret)))
            .transpose()
    })
    .await
}

pub(crate) async fn insert(pool: &Pool, new: &Webhook, secret_ref: &str) -> Result<(), StoreError> {
    let (id, json, secret) = (new.id.clone(), json_of(new), secret_ref.to_owned());
    pool.write(move |tx| {
        tx.execute(
            "INSERT INTO automation_webhook(id, json, secret_ref) VALUES (?1, ?2, ?3)",
            params![id, json, secret],
        )?;
        Ok(())
    })
    .await
}

fn json_of(hook: &Webhook) -> String {
    serde_json::json!(hook).to_string()
}

pub(crate) async fn update(pool: &Pool, changed: &Webhook) -> Result<(), StoreError> {
    let (id, json) = (changed.id.clone(), json_of(changed));
    pool.write(move |tx| {
        tx.execute(
            "UPDATE automation_webhook SET json = ?2 WHERE id = ?1",
            params![id, json],
        )?;
        Ok(())
    })
    .await
}

/// Removes the webhook with its waiting messages; gives the reference of its secret.
pub(crate) async fn delete(pool: &Pool, id: &str) -> Result<Option<String>, StoreError> {
    let id = id.to_owned();
    pool.write(move |tx| {
        let secret = tx
            .query_row(
                "SELECT secret_ref FROM automation_webhook WHERE id = ?1",
                params![id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        tx.execute(
            "DELETE FROM automation_delivery WHERE webhook = ?1",
            params![id],
        )?;
        tx.execute("DELETE FROM automation_webhook WHERE id = ?1", params![id])?;
        Ok(secret)
    })
    .await
}

/// Puts the event on the list of every enabled webhook that asks for it, for a first try at once.
/// An event that is already there is not put again.
pub(crate) async fn enqueue(pool: &Pool, stored: &StoredEvent) -> Result<(), StoreError> {
    let (id, name, at) = (
        stored.id,
        event_name(&stored.event).to_owned(),
        stored.at.div_euclid(1000),
    );
    pool.write(move |tx| {
        let mut statement = tx.prepare("SELECT json FROM automation_webhook ORDER BY rowid")?;
        let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
        for json in rows {
            let found = hook(&json?)?;
            if found.enabled && found.events.contains(&name) {
                tx.execute(
                    "INSERT OR IGNORE INTO automation_delivery(webhook, event_id, tries, next_at) \
                     VALUES (?1, ?2, 0, ?3)",
                    params![found.id, id, at],
                )?;
            }
        }
        Ok(())
    })
    .await
}

/// The messages whose time has come, oldest first, for webhooks that are enabled.
pub(crate) async fn due(pool: &Pool, now: i64) -> Result<Vec<Due>, StoreError> {
    pool.read(move |db| {
        let mut statement = db.prepare(
            "SELECT w.json, w.secret_ref, d.event_id, d.tries FROM automation_delivery d \
             JOIN automation_webhook w ON w.id = d.webhook \
             WHERE d.next_at <= ?1 AND json_extract(w.json, '$.enabled') = 1 \
             ORDER BY d.next_at, d.event_id",
        )?;
        let rows = statement.query_map(params![now], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        rows.map(|row| {
            let (json, secret_ref, event_id, tries) = row?;
            Ok(Due {
                hook: hook(&json)?,
                secret_ref,
                event_id,
                tries,
            })
        })
        .collect()
    })
    .await
}

/// Writes down a try: the count, the next time, the last status and the event that tells the end.
pub(crate) async fn record(pool: &Pool, tried: Tried) -> Result<(), StoreError> {
    pool.write(move |tx| {
        tx.execute(
            "UPDATE automation_delivery SET tries = ?3, next_at = ?4 \
             WHERE webhook = ?1 AND event_id = ?2",
            params![tried.webhook, tried.event_id, tried.tries, tried.next_at],
        )?;
        tx.execute(
            "UPDATE automation_webhook SET json = json_set(json, '$.last_status', \
             COALESCE(?2, json_extract(json, '$.last_status'))) WHERE id = ?1",
            params![tried.webhook, tried.status],
        )?;
        tried
            .tell
            .iter()
            .try_for_each(|event| append(tx, event).map(|_| ()))
    })
    .await
}
