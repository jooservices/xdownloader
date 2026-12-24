//! `/remotes`: save, change and remove a connection, and look into its folders.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use xd_api_kit::{ApiState, Problem};
use xd_core::source::{Request, SourceError};
use xd_net_kit::ListedEntry;

use super::Remotes;
use crate::remote::{Change, Fields, Input, Remote, invalid};
use crate::store;

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "remote.missing")
}

fn unreachable() -> Problem {
    Problem::new(StatusCode::BAD_GATEWAY, "source.unreachable")
}

/// A new id: `rm_` and 32 hexadecimal digits from the random keys of the system.
fn new_id() -> String {
    let part = || RandomState::new().build_hasher().finish();
    format!("rm_{:016x}{:016x}", part(), part())
}

fn read<T: serde::de::DeserializeOwned>(body: &Bytes) -> Result<T, Problem> {
    serde_json::from_slice(body).map_err(|_| invalid("body"))
}

/// All saved connections.
#[utoipa::path(
    get,
    path = "/remotes",
    responses((status = 200, description = "Done", body = Vec<Remote>)),
)]
pub(super) async fn list(State(api): State<ApiState>) -> Result<Json<Vec<Remote>>, Problem> {
    Ok(Json(store::all(&api.pool).await?))
}

/// Saves a connection.
#[utoipa::path(
    post,
    path = "/remotes",
    request_body = Input,
    responses(
        (status = 201, description = "Created", body = Remote),
        (status = 422, description = "remote.invalid {field}", body = Problem),
    ),
)]
pub(super) async fn add(
    State(api): State<ApiState>,
    body: Bytes,
) -> Result<(StatusCode, Json<Remote>), Problem> {
    let fields = read::<Input>(&body)?.fields()?;
    let remote = Remote {
        id: new_id(),
        fields,
    };
    store::insert(&api.pool, &remote).await?;
    Ok((StatusCode::CREATED, Json(remote)))
}

/// Changes the fields of a connection that are sent.
#[utoipa::path(
    patch,
    path = "/remotes/{id}",
    params(("id" = String, Path)),
    request_body = Change,
    responses(
        (status = 200, description = "Done", body = Remote),
        (status = 404, description = "remote.missing", body = Problem),
        (status = 422, description = "remote.invalid {field}", body = Problem),
    ),
)]
pub(super) async fn change(
    State(api): State<ApiState>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Json<Remote>, Problem> {
    let found = store::one(&api.pool, &id).await?.ok_or_else(missing)?;
    let fields = read::<Change>(&body)?.apply(found.fields)?;
    let remote = Remote { id, fields };
    store::update(&api.pool, &remote).await?;
    Ok(Json(remote))
}

/// Removes a connection.
#[utoipa::path(
    delete,
    path = "/remotes/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 404, description = "remote.missing", body = Problem),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    store::delete(&api.pool, &id)
        .await?
        .then_some(StatusCode::NO_CONTENT)
        .ok_or_else(missing)
}

/// Which folder, and where its page starts.
#[derive(Deserialize, IntoParams)]
pub(super) struct Where {
    path: Option<String>,
    cursor: Option<String>,
}

/// A file or folder, as the client sees it.
#[derive(Serialize, ToSchema)]
pub(super) struct RemoteEntry {
    name: String,
    path: String,
    folder: bool,
    size: Option<u64>,
    #[schema(value_type = Option<String>, format = DateTime)]
    modified_at: Option<String>,
}

/// One page of a folder.
#[derive(Serialize, ToSchema)]
pub(super) struct Entries {
    items: Vec<RemoteEntry>,
    next: Option<String>,
}

fn rfc3339(milliseconds: i64) -> Option<String> {
    let nanoseconds = i128::from(milliseconds) * 1_000_000;
    OffsetDateTime::from_unix_timestamp_nanos(nanoseconds)
        .ok()?
        .format(&Rfc3339)
        .ok()
}

fn shown(entry: ListedEntry) -> RemoteEntry {
    RemoteEntry {
        modified_at: entry.modified.and_then(rfc3339),
        name: entry.name,
        path: entry.path,
        folder: entry.folder,
        size: entry.size,
    }
}

/// What the listing needs to know about the connection. The password is not here, only its
/// reference; the site and the options carry the rest.
fn request(fields: &Fields) -> Request {
    let options = json!({ "user": fields.user, "bucket": fields.bucket, "region": fields.region });
    Request {
        link: format!("{}://{}:{}", fields.protocol, fields.host, fields.port),
        credential: fields.credential.clone(),
        options: [(crate::MODULE.to_owned(), options)].into(),
        ..Request::default()
    }
}

/// The answer of a listing that failed, with the folder it was asked for.
fn refused(error: SourceError, path: &str) -> Problem {
    match error {
        SourceError::AuthRequired => Problem::new(StatusCode::UNAUTHORIZED, "source.sign_in"),
        SourceError::Permanent(failure) if failure.code == "remote.denied" => {
            Problem::from_failure(StatusCode::FORBIDDEN, failure).with("path", path)
        }
        SourceError::Permanent(failure) if failure.code == "sftp.host_key" => {
            Problem::from_failure(StatusCode::CONFLICT, failure)
        }
        SourceError::Transient { .. } | SourceError::Changed | SourceError::Permanent(_) => {
            unreachable()
        }
    }
}

/// One page of a folder of a connection: 200 entries after the cursor.
#[utoipa::path(
    get,
    path = "/remotes/{id}/entries",
    params(("id" = String, Path), Where),
    responses(
        (status = 200, description = "Done", body = Entries),
        (status = 401, description = "source.sign_in", body = Problem),
        (status = 403, description = "remote.denied", body = Problem),
        (status = 404, description = "remote.missing", body = Problem),
        (status = 409, description = "sftp.host_key {fingerprint, kind, previous}", body = Problem),
        (status = 502, description = "source.unreachable", body = Problem),
    ),
)]
pub(super) async fn entries(
    State(api): State<ApiState>,
    Extension(remotes): Extension<Arc<Remotes>>,
    Path(id): Path<String>,
    Query(at): Query<Where>,
) -> Result<Json<Entries>, Problem> {
    let found = store::one(&api.pool, &id).await?.ok_or_else(missing)?;
    let listing = remotes
        .listings
        .get(&found.fields.protocol)
        .ok_or_else(unreachable)?;
    let lane = remotes.lanes.allowed().into_iter().next();
    let lane = lane.ok_or_else(unreachable)?;
    let path = at.path.unwrap_or_else(|| found.fields.path.clone());
    let (items, next) = listing
        .list(&request(&found.fields), &path, at.cursor.as_deref(), &*lane)
        .await
        .map_err(|error| refused(error, &path))?;
    let items = items.into_iter().map(shown).collect();
    Ok(Json(Entries { items, next }))
}
