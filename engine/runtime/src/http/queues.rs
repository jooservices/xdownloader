//! `/queues`: the queues, their limits and the waiting order of their downloads.
//!
//! The queue `main` always exists and cannot be deleted. A queue and its order have one revision;
//! every change needs the revision the client read and every change tells a `Changed` event in the
//! same transaction. What a user may set is checked here: the core has no queues yet (XDWL-136).
use axum::Json;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use bytes::Bytes;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use xd_api_kit::{ApiState, IfMatch, Problem, etag};
use xd_core::control::Event;
use xd_store_kit::{StoreError, Tx, append};

use super::operations::new_id;
use super::problem::queue_invalid;
use super::wire::{ProblemBody, nullable_int, present};
use crate::store::{MAIN, UNPLACED};

/// A queue as the clients read it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct Queue {
    /// `main` or `q_` and 26 characters.
    pub id: String,
    pub name: String,
    pub files_at_once: i64,
    #[schema(schema_with = nullable_int)]
    pub per_site: Option<i64>,
    #[schema(schema_with = nullable_int)]
    pub bytes_per_sec: Option<i64>,
    pub paused: bool,
    /// How many of its downloads wait for their turn.
    pub waiting: i64,
    pub revision: i64,
}

/// What a client sends to make a queue.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct QueueInput {
    pub name: String,
    pub files_at_once: i64,
    #[schema(schema_with = nullable_int)]
    pub per_site: Option<i64>,
    #[schema(schema_with = nullable_int)]
    pub bytes_per_sec: Option<i64>,
    pub paused: bool,
}

/// A change. A field that is missing stays as it is; `null` is no limit.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct QueueChange {
    #[schema(value_type = String)]
    name: Option<String>,
    #[schema(value_type = i64)]
    files_at_once: Option<i64>,
    #[serde(default, deserialize_with = "present")]
    #[schema(schema_with = nullable_int)]
    per_site: Option<Option<i64>>,
    #[serde(default, deserialize_with = "present")]
    #[schema(schema_with = nullable_int)]
    bytes_per_sec: Option<Option<i64>>,
    #[schema(value_type = bool)]
    paused: Option<bool>,
}

/// The new order: ids of downloads, first to run first.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct QueueOrder {
    pub ids: Vec<String>,
}

impl QueueInput {
    fn merged(queue: &Queue, change: QueueChange) -> Self {
        Self {
            name: change.name.unwrap_or_else(|| queue.name.clone()),
            files_at_once: change.files_at_once.unwrap_or(queue.files_at_once),
            per_site: change.per_site.unwrap_or(queue.per_site),
            bytes_per_sec: change.bytes_per_sec.unwrap_or(queue.bytes_per_sec),
            paused: change.paused.unwrap_or(queue.paused),
        }
    }

    /// The first field that cannot be used. A limit is at least one; `null` is no limit.
    fn check(&self) -> Result<(), Refused> {
        let limit = |value: Option<i64>| value.is_none_or(|number| number >= 1);
        let fields = [
            ("name", !self.name.trim().is_empty()),
            ("files_at_once", self.files_at_once >= 1),
            ("per_site", limit(self.per_site)),
            ("bytes_per_sec", limit(self.bytes_per_sec)),
        ];
        match fields.iter().find(|(_, usable)| !usable) {
            Some((field, _)) => Err(Refused::Invalid(field)),
            None => Ok(()),
        }
    }
}

/// Why the store refused a change.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    Missing,
    Main,
    Old(u64),
    Invalid(&'static str),
}

impl Refused {
    /// The error of the transaction, or the queue it found.
    fn of(queue: Option<Queue>, read: u64) -> Result<Queue, Self> {
        let queue = queue.ok_or(Self::Missing)?;
        let now = u64::try_from(queue.revision).unwrap_or(0);
        if now == read {
            Ok(queue)
        } else {
            Err(Self::Old(now))
        }
    }
}

impl From<Refused> for Problem {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Missing => Self::new(StatusCode::NOT_FOUND, "queue.missing"),
            Refused::Main => Self::new(StatusCode::CONFLICT, "queue.main"),
            Refused::Old(current) => {
                Self::new(StatusCode::PRECONDITION_FAILED, "revision.old").with("current", current)
            }
            Refused::Invalid(field) => queue_invalid(field),
        }
    }
}

type Done<T> = Result<Result<T, Refused>, StoreError>;

/// The columns of a queue and how many of its downloads wait.
fn columns() -> String {
    format!(
        "id, name, files_at_once, per_site, bytes_per_sec, paused, revision, \
         (SELECT COUNT(*) FROM core_download WHERE state = 'queued' \
          AND COALESCE(queue, '{MAIN}') = core_queue.id)"
    )
}

fn queue_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<Queue> {
    Ok(Queue {
        id: row.get(0)?,
        name: row.get(1)?,
        files_at_once: row.get(2)?,
        per_site: row.get(3)?,
        bytes_per_sec: row.get(4)?,
        paused: row.get(5)?,
        revision: row.get(6)?,
        waiting: row.get(7)?,
    })
}

fn find(c: &Connection, id: &str) -> Result<Option<Queue>, StoreError> {
    let sql = format!("SELECT {} FROM core_queue WHERE id = ?1", columns());
    Ok(c.query_row(&sql, params![id], queue_of).optional()?)
}

fn all(c: &Connection) -> Result<Vec<Queue>, StoreError> {
    let sql = format!("SELECT {} FROM core_queue ORDER BY position, id", columns());
    let mut statement = c.prepare(&sql)?;
    let rows = statement.query_map([], queue_of)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The queue, when the revision of the client is the one that exists.
fn current(c: &Connection, id: &str, read: u64) -> Done<Queue> {
    Ok(Refused::of(find(c, id)?, read))
}

/// The next revision, and the event that tells it, in the transaction of the change.
fn bump(tx: &Tx<'_>, queue: &Queue) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE core_queue SET revision = revision + 1 WHERE id = ?1",
        params![queue.id],
    )?;
    let revision = u64::try_from(queue.revision).unwrap_or(0) + 1;
    let id = queue.id.clone();
    append(tx, &Event::Changed { id, revision }).map(drop)
}

fn insert(tx: &Tx<'_>, input: &QueueInput) -> Result<Queue, StoreError> {
    let id = new_id("q_");
    tx.execute(
        "INSERT INTO core_queue(id, name, files_at_once, per_site, bytes_per_sec, paused, position, revision) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, (SELECT MAX(position) + 1 FROM core_queue), 1)",
        params![id, input.name, input.files_at_once, input.per_site, input.bytes_per_sec, input.paused],
    )?;
    let revision = 1;
    let event = Event::Changed {
        id: id.clone(),
        revision,
    };
    append(tx, &event)?;
    Ok(Queue {
        id,
        name: input.name.clone(),
        files_at_once: input.files_at_once,
        per_site: input.per_site,
        bytes_per_sec: input.bytes_per_sec,
        paused: input.paused,
        waiting: 0,
        revision: 1,
    })
}

/// The change of a queue that the client read at `read`.
fn change_queue(tx: &Tx<'_>, id: &str, read: u64, change: QueueChange) -> Done<Queue> {
    let queue = match current(tx, id, read)? {
        Ok(queue) => queue,
        Err(refused) => return Ok(Err(refused)),
    };
    let input = QueueInput::merged(&queue, change);
    if let Err(refused) = input.check() {
        return Ok(Err(refused));
    }
    tx.execute(
        "UPDATE core_queue SET name = ?2, files_at_once = ?3, per_site = ?4, bytes_per_sec = ?5, paused = ?6 \
         WHERE id = ?1",
        params![id, input.name, input.files_at_once, input.per_site, input.bytes_per_sec, input.paused],
    )?;
    bump(tx, &queue)?;
    Ok(Ok(find(tx, id)?.unwrap_or(queue)))
}

/// The downloads of the queue in their waiting order.
fn members(c: &Connection, id: &str) -> Result<Vec<String>, StoreError> {
    let mut statement = c.prepare(&format!(
        "SELECT id FROM core_download WHERE COALESCE(queue, '{MAIN}') = ?1 ORDER BY \
         COALESCE((SELECT place FROM core_queue_place WHERE download_id = core_download.id AND queue = ?1), \
         {UNPLACED} + priority), id"
    ))?;
    let rows = statement.query_map(params![id], |row| row.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The given downloads first, in the given order, then the others as they were. A download that
/// is not in the queue, or named twice, makes no order.
fn reordered(have: Vec<String>, ids: &[String]) -> Option<Vec<String>> {
    let known = ids.iter().all(|id| have.contains(id));
    let once = ids
        .iter()
        .enumerate()
        .all(|(at, id)| !ids[..at].contains(id));
    (known && once).then(|| {
        let rest = have.into_iter().filter(|id| !ids.contains(id));
        ids.iter().cloned().chain(rest).collect()
    })
}

fn arrange(tx: &Tx<'_>, id: &str, read: u64, ids: &[String]) -> Done<Queue> {
    let queue = match current(tx, id, read)? {
        Ok(queue) => queue,
        Err(refused) => return Ok(Err(refused)),
    };
    let Some(order) = reordered(members(tx, id)?, ids) else {
        return Ok(Err(Refused::Invalid("ids")));
    };
    tx.execute("DELETE FROM core_queue_place WHERE queue = ?1", params![id])?;
    for (place, download) in (0_i64..).zip(&order) {
        tx.execute(
            "INSERT OR REPLACE INTO core_queue_place(download_id, queue, place) VALUES (?1, ?2, ?3)",
            params![download, id, place],
        )?;
    }
    bump(tx, &queue)?;
    Ok(Ok(find(tx, id)?.unwrap_or(queue)))
}

/// Deletes the queue; its downloads belong to the main queue afterwards.
fn drop_queue(tx: &Tx<'_>, id: &str) -> Done<()> {
    if id == MAIN {
        return Ok(Err(Refused::Main));
    }
    if find(tx, id)?.is_none() {
        return Ok(Err(Refused::Missing));
    }
    tx.execute(
        "UPDATE core_download SET queue = NULL, plan_json = json_set(plan_json, '$.queue', json('null')) \
         WHERE queue = ?1",
        params![id],
    )?;
    tx.execute("DELETE FROM core_queue_place WHERE queue = ?1", params![id])?;
    tx.execute("DELETE FROM core_queue WHERE id = ?1", params![id])?;
    append(tx, &Event::Removed { id: id.to_owned() })?;
    Ok(Ok(()))
}

/// Tells the engine that a queue changed, so that the limits are used at once.
fn told(api: &ApiState, event: Event) {
    let _ = api.events.0.send(event);
}

/// [`told`] for a queue that exists with this revision.
fn told_changed(api: &ApiState, queue: &Queue) {
    let revision = u64::try_from(queue.revision).unwrap_or(0);
    told(
        api,
        Event::Changed {
            id: queue.id.clone(),
            revision,
        },
    );
}

fn shown(status: StatusCode, queue: &Queue) -> Response {
    let revision = u64::try_from(queue.revision).unwrap_or(0);
    let headers = AppendHeaders([(header::ETAG, etag(revision))]);
    (status, headers, Json(queue)).into_response()
}

fn parse<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Problem> {
    serde_json::from_slice(body).map_err(|_| queue_invalid("body"))
}

/// Every queue, the main one first.
#[utoipa::path(
    get,
    path = "/queues",
    responses((status = 200, description = "Done", body = Vec<Queue>)),
)]
pub(super) async fn list(State(api): State<ApiState>) -> Result<Json<Vec<Queue>>, Problem> {
    Ok(Json(api.pool.read(all).await?))
}

/// Makes a queue.
#[utoipa::path(
    post,
    path = "/queues",
    request_body = QueueInput,
    responses(
        (status = 201, description = "Created", body = Queue),
        (status = 422, description = "queue.invalid {field}", body = ProblemBody),
    ),
)]
pub(super) async fn create(State(api): State<ApiState>, body: Bytes) -> Result<Response, Problem> {
    let input: QueueInput = parse(&body)?;
    input.check()?;
    let queue = api.pool.write(move |tx| insert(tx, &input)).await?;
    told_changed(&api, &queue);
    Ok(shown(StatusCode::CREATED, &queue))
}

/// Changes the limits, the name or the pause of a queue.
#[utoipa::path(
    patch,
    path = "/queues/{id}",
    params(("id" = String, Path), ("If-Match" = String, Header)),
    request_body = QueueChange,
    responses(
        (status = 200, description = "Done", body = Queue),
        (status = 404, description = "queue.missing", body = ProblemBody),
        (status = 412, description = "revision.old", body = ProblemBody),
        (status = 422, description = "queue.invalid {field}", body = ProblemBody),
    ),
)]
pub(super) async fn change(
    State(api): State<ApiState>,
    Path(id): Path<String>,
    read: IfMatch,
    body: Bytes,
) -> Result<Response, Problem> {
    let change: QueueChange = parse(&body)?;
    let read = read.required()?;
    let queue = api
        .pool
        .write(move |tx| change_queue(tx, &id, read, change))
        .await??;
    told_changed(&api, &queue);
    Ok(shown(StatusCode::OK, &queue))
}

/// Deletes a queue; its downloads move to the main queue.
#[utoipa::path(
    delete,
    path = "/queues/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 404, description = "queue.missing", body = ProblemBody),
        (status = 409, description = "queue.main", body = ProblemBody),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    let gone = id.clone();
    api.pool.write(move |tx| drop_queue(tx, &id)).await??;
    told(&api, Event::Removed { id: gone });
    Ok(StatusCode::NO_CONTENT)
}

/// Puts the downloads in the order of `ids`; the ones not named follow in their old order. An id
/// that is not a download of the queue, or that is named twice, is 422 `queue.invalid` with the
/// field `ids`.
#[utoipa::path(
    put,
    path = "/queues/{id}/order",
    params(("id" = String, Path), ("If-Match" = String, Header)),
    request_body = QueueOrder,
    responses(
        (status = 200, description = "Done", body = Queue),
        (status = 404, description = "queue.missing", body = ProblemBody),
        (status = 412, description = "revision.old", body = ProblemBody),
        (status = 422, description = "queue.invalid {field}", body = ProblemBody),
    ),
)]
pub(super) async fn order(
    State(api): State<ApiState>,
    Path(id): Path<String>,
    read: IfMatch,
    body: Bytes,
) -> Result<Response, Problem> {
    let wanted: QueueOrder = parse(&body)?;
    let read = read.required()?;
    let queue = api
        .pool
        .write(move |tx| arrange(tx, &id, read, &wanted.ids))
        .await??;
    told_changed(&api, &queue);
    Ok(shown(StatusCode::OK, &queue))
}
