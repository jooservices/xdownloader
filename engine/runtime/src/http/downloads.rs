//! `/downloads` and `/storage/roots`.
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::{Extension, Json};
use bytes::Bytes;
use serde::Deserialize;
use utoipa::IntoParams;
use xd_api_kit::ApiState;
use xd_core::control::{ControlError, Downloads, Page, Query as Asked, Snapshot, Target};
use xd_core::files::Removal;

use super::convert::{check_names, download};
use super::filter::ListQuery;
use super::problem::ApiError;
use super::support::{etag, if_match, parse};
use super::wire::{Download, DownloadChange, DownloadPage, NewDownload, Problem, Root};
use super::{App, DEFAULT_ROOT};

/// The longest page the core gives; the total is counted in pages of this size.
const LONGEST: u16 = 500;
const PREFIX: &str = "/api/v1";

fn shown(status: StatusCode, snapshot: &Snapshot) -> Response {
    let headers = AppendHeaders([(header::ETAG, etag(snapshot.revision))]);
    (status, headers, Json(download(snapshot))).into_response()
}

impl App {
    /// A folder and a name that stay inside an allowed folder, and a folder that is allowed.
    async fn allow(&self, target: &Target) -> Result<(), ApiError> {
        check_names(target)?;
        if !target.root.is_empty() && self.files.free(&target.root).await.is_err() {
            return Err(ApiError::not_allowed("root"));
        }
        Ok(())
    }
}

/// How many downloads the filter finds. The core counts nothing, so a page that is not the only
/// one is counted by reading the pages one after the other.
async fn total(downloads: &dyn Downloads, query: &Asked, page: &Page) -> u64 {
    if page.next.is_none() && query.after.is_none() {
        return u64::from(query.skip) + page.items.len() as u64;
    }
    let mut count = 0;
    let mut after = None;
    loop {
        let part = downloads
            .list(Asked {
                skip: 0,
                after: after.take(),
                limit: LONGEST,
                ..query.clone()
            })
            .await;
        count += part.items.len() as u64;
        match part.next {
            Some(next) => after = Some(next),
            None => return count,
        }
    }
}

/// The page of downloads that the filter finds.
#[utoipa::path(
    get,
    path = "/downloads",
    params(ListQuery),
    responses(
        (status = 200, description = "Done", body = DownloadPage),
        (status = 422, description = "filter.invalid", body = Problem),
    ),
)]
pub(super) async fn list(
    State(api): State<ApiState>,
    Query(params): Query<ListQuery>,
) -> Result<Json<DownloadPage>, ApiError> {
    let query = params.query()?;
    let page = api.downloads.list(query.clone()).await;
    let total = total(api.downloads.as_ref(), &query, &page).await;
    Ok(Json(DownloadPage {
        items: page.items.iter().map(download).collect::<Vec<Download>>(),
        next: page.next,
        total,
    }))
}

/// Adds a download. One `Idempotency-Key` makes one download.
#[utoipa::path(
    post,
    path = "/downloads",
    params(("Idempotency-Key" = Option<String>, Header)),
    request_body = NewDownload,
    responses(
        (status = 201, description = "Created", body = Download),
        (status = 403, description = "gate.denied", body = Problem),
        (status = 422, description = "link.invalid, folder.not_allowed", body = Problem),
    ),
)]
pub(super) async fn add(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let new: NewDownload = parse(&body)?;
    let draft = new.draft.clone();
    let new = new.build()?;
    app.allow(&new.target).await?;
    let key = headers
        .get("idempotency-key")
        .and_then(|value| value.to_str().ok());
    let id = app.once.run(key, api.downloads.add(new)).await?;
    draft.iter().for_each(|draft| {
        app.drafts.take(draft);
    });
    let snapshot = api.downloads.get(&id).await.ok_or_else(ApiError::missing)?;
    let location = AppendHeaders([(header::LOCATION, format!("{PREFIX}/downloads/{id}"))]);
    Ok((location, shown(StatusCode::CREATED, &snapshot)).into_response())
}

/// One download.
#[utoipa::path(
    get,
    path = "/downloads/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 200, description = "Done", body = Download),
        (status = 404, description = "download.missing", body = Problem),
    ),
)]
pub(super) async fn get(
    State(api): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let snapshot = api.downloads.get(&id).await.ok_or_else(ApiError::missing)?;
    Ok(shown(StatusCode::OK, &snapshot))
}

/// The revision the client read must be the one that exists, unless only the wish changes.
fn precondition(
    read: Option<u64>,
    change: &DownloadChange,
    now: &Snapshot,
) -> Result<(), ApiError> {
    match read {
        None if change.needs_revision() => Err(ApiError::revision_missing()),
        Some(read) if read != now.revision => Err(ControlError::Conflict {
            current: now.revision,
        }
        .into()),
        _ => Ok(()),
    }
}

/// Changes a download. Plan, extras and target are merged field by field; `null` sets the automatic value.
#[utoipa::path(
    patch,
    path = "/downloads/{id}",
    params(("id" = String, Path), ("If-Match" = Option<String>, Header)),
    request_body = DownloadChange,
    responses(
        (status = 200, description = "Done", body = Download),
        (status = 404, description = "download.missing", body = Problem),
        (status = 409, description = "download.not_resumable", body = Problem),
        (status = 412, description = "revision.old", body = Problem),
        (status = 422, description = "folder.not_allowed", body = Problem),
        (status = 428, description = "revision.missing", body = Problem),
    ),
)]
pub(super) async fn change(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let change: DownloadChange = parse(&body)?;
    let read = if_match(&headers)?;
    let now = api.downloads.get(&id).await.ok_or_else(ApiError::missing)?;
    precondition(read, &change, &now)?;
    let patch = change.patch(&now)?;
    if let Some(target) = patch.as_ref().and_then(|patch| patch.target.as_ref()) {
        app.allow(target).await?;
    }
    let patched = patch.is_some();
    if let Some(patch) = patch {
        api.downloads.patch(&id, patch, read).await?;
    }
    if let Some(wish) = change.desired_state {
        let read = read.filter(|_| !patched);
        api.downloads.set(&id, wish, read).await?;
    }
    let after = api.downloads.get(&id).await.ok_or_else(ApiError::missing)?;
    Ok(shown(StatusCode::OK, &after))
}

/// What happens to the files.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct RemoveQuery {
    /// `trash` or `delete`; without it the file stays.
    files: Option<String>,
}

impl RemoveQuery {
    fn removal(&self) -> Result<Option<Removal>, ApiError> {
        match self.files.as_deref() {
            None => Ok(None),
            Some("trash") => Ok(Some(Removal::Trash)),
            Some("delete") => Ok(Some(Removal::Delete)),
            Some(_) => Err(ApiError::invalid()),
        }
    }
}

/// Takes a download out of the list. Without `files` the file stays.
///
/// A wrong `files` is 422 `link.invalid` and a missing `If-Match` is 428 `revision.missing`; the
/// approved file does not list them for this operation.
#[utoipa::path(
    delete,
    path = "/downloads/{id}",
    params(("id" = String, Path), ("If-Match" = String, Header), RemoveQuery),
    responses(
        (status = 204, description = "Done"),
        (status = 404, description = "download.missing", body = Problem),
        (status = 412, description = "revision.old", body = Problem),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Query(query): Query<RemoveQuery>,
) -> Result<StatusCode, ApiError> {
    let files = query.removal()?;
    let read = if_match(&headers)?.ok_or_else(ApiError::revision_missing)?;
    api.downloads.remove(&id, files, Some(read)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The folders the user may use: the download folder of the system, until more are added.
#[utoipa::path(
    get,
    path = "/storage/roots",
    responses((status = 200, description = "Done", body = Vec<Root>)),
)]
pub(super) async fn roots(Extension(app): Extension<Arc<App>>) -> Json<Vec<Root>> {
    let free = app.files.free(DEFAULT_ROOT).await;
    let bytes = free.as_ref().ok().copied().unwrap_or(0);
    Json(vec![Root {
        id: DEFAULT_ROOT.to_owned(),
        path: app.folder.clone(),
        free_bytes: bytes,
        total_bytes: bytes,
        writable: free.is_ok(),
        default: true,
    }])
}
