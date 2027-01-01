//! `/downloads` and `/storage/roots`.
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{AppendHeaders, IntoResponse, Response};
use axum::{Extension, Json};
use bytes::Bytes;
use serde::Deserialize;
use utoipa::IntoParams;
use xd_api_kit::{ApiState, IfMatch, MAX_LIMIT, Problem, etag};
use xd_core::control::{ControlError, Downloads, New, Page, Query as Asked, Snapshot, Target};
use xd_core::files::Removal;
use xd_feature_library::{presence_of, result_of, save_text, text_of};

use super::convert::{check_names, download};
use super::filter::{ListQuery, core_limit};
use super::problem::{control, curl_error, invalid, missing, not_allowed};
use super::support::{keyed, parse};
use super::wire::{Download, DownloadChange, DownloadPage, NewDownload, ProblemBody, Root};
use super::{App, DEFAULT_ROOT, PREFIX};

/// The wire view of a download, including its library text, post-download step result, presence,
/// and completion time (`core_download.finished_at`, falling back to `library_presence.finished_at`
/// for downloads completed before completion times were recorded).
async fn render(api: &ApiState, snapshot: &Snapshot) -> Result<Download, Problem> {
    let text = text_of(&api.pool, &snapshot.id).await?;
    let step = result_of(&api.pool, &snapshot.id).await?;
    let (presence, fallback) = presence_of(&api.pool, &snapshot.id).await?;
    let finished = crate::store::finished_at(&api.pool, &snapshot.id)
        .await?
        .or(fallback);
    Ok(download(snapshot, text, step, (presence, finished)))
}

async fn shown(
    api: &ApiState,
    status: StatusCode,
    snapshot: &Snapshot,
) -> Result<Response, Problem> {
    let headers = AppendHeaders([(header::ETAG, etag(snapshot.revision))]);
    let item = render(api, snapshot).await?;
    Ok((status, headers, Json(item)).into_response())
}

impl App {
    /// A folder and a name that stay inside an allowed folder, and a folder that is allowed.
    pub(super) async fn allow(&self, target: &Target) -> Result<(), Problem> {
        check_names(target)?;
        if !target.root.is_empty() && self.files.free(&target.root).await.is_err() {
            return Err(not_allowed("root"));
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
                limit: core_limit(MAX_LIMIT),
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
        (status = 422, description = "filter.invalid", body = ProblemBody),
    ),
)]
pub(super) async fn list(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    Query(params): Query<ListQuery>,
) -> Result<Json<DownloadPage>, Problem> {
    let query = params.query()?;
    app.tidy_if_due(&api.downloads);
    let page = api.downloads.list(query.clone()).await;
    let total = total(api.downloads.as_ref(), &query, &page).await;
    let mut items = Vec::with_capacity(page.items.len());
    for snapshot in &page.items {
        items.push(render(&api, snapshot).await?);
    }
    Ok(Json(DownloadPage {
        items,
        next: page.next,
        total,
    }))
}

/// The download and its answer, without the key. A pattern or a paste adds every link and answers
/// with the first one. Several links share one bundle when the client did not name one.
async fn create(api: &ApiState, app: &App, body: &[u8]) -> Result<Response, Problem> {
    let new: NewDownload = parse(body)?;
    let draft = new.draft.clone();
    let id = added(api, app, &new).await?;
    draft.iter().for_each(|draft| {
        app.drafts.take(draft);
    });
    let snapshot = api.downloads.get(&id).await.ok_or_else(missing)?;
    let location = AppendHeaders([(header::LOCATION, format!("{PREFIX}/downloads/{id}"))]);
    let shown = shown(api, StatusCode::CREATED, &snapshot).await?;
    Ok((location, shown).into_response())
}

async fn added(api: &ApiState, app: &App, new: &NewDownload) -> Result<String, Problem> {
    let prepared = match (new.url.as_deref(), new.curl.as_deref()) {
        (Some(raw_url), None) => {
            let urls = super::batch::expand_urls(raw_url)?;
            let group = super::batch::shared_group(&api.pool, &new.group, &urls, raw_url).await?;
            drafts(app, new, &urls, group.as_deref()).await?
        }
        (None, Some(command)) => {
            let allow_insecure = new.insecure_tls_consent.unwrap_or(false);
            let parsed =
                xd_feature_capture::domain::curl::parse_with_consent(command, allow_insecure)
                    .map_err(curl_error)?;
            let made = new.clone().build_from_curl(parsed)?;
            app.allow(&made.target).await?;
            vec![made]
        }
        _ => return Err(invalid()),
    };
    let mut first = None;
    for item in prepared {
        let id = api.downloads.add(item).await.map_err(control)?;
        first.get_or_insert(id);
    }
    first.ok_or_else(invalid)
}

async fn drafts(
    app: &App,
    new: &NewDownload,
    urls: &[String],
    group: Option<&str>,
) -> Result<Vec<New>, Problem> {
    let mut all = Vec::with_capacity(urls.len());
    for url in urls {
        all.push(one_download(app, new, url, group).await?);
    }
    Ok(all)
}

async fn one_download(
    app: &App,
    new: &NewDownload,
    url: &str,
    group: Option<&str>,
) -> Result<New, Problem> {
    let mut copy = new.clone();
    copy.url = Some(url.to_owned());
    if let Some(group) = group {
        copy.group = Some(group.to_owned());
    }
    app.adopt_resolution(&mut copy);
    let made = copy.build()?;
    app.allow(&made.target).await?;
    Ok(made)
}

/// Adds a download. One `Idempotency-Key` makes one download; the same key with another body is
/// 422 `idempotency.mismatch`.
#[utoipa::path(
    post,
    path = "/downloads",
    params(("Idempotency-Key" = Option<String>, Header)),
    request_body = NewDownload,
    responses(
        (status = 201, description = "Created", body = Download),
        (status = 403, description = "gate.denied", body = ProblemBody),
        (status = 422, description = "link.invalid, folder.not_allowed, batch.too_many, batch.line, curl.invalid, curl.file_refused, curl.needs_consent", body = ProblemBody),
    ),
)]
pub(super) async fn add(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let run = async || {
        let made = create(&api, &app, &body).await;
        made.unwrap_or_else(IntoResponse::into_response)
    };
    keyed(&api, &headers, "/downloads", &body, run).await
}

/// One download.
#[utoipa::path(
    get,
    path = "/downloads/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 200, description = "Done", body = Download),
        (status = 404, description = "download.missing", body = ProblemBody),
    ),
)]
pub(super) async fn get(
    State(api): State<ApiState>,
    Path(id): Path<String>,
) -> Result<Response, Problem> {
    let snapshot = api.downloads.get(&id).await.ok_or_else(missing)?;
    shown(&api, StatusCode::OK, &snapshot).await
}

/// The revision the client read must be the one that exists, unless only the wish changes.
fn precondition(read: IfMatch, change: &DownloadChange, now: &Snapshot) -> Result<(), Problem> {
    match read.0 {
        None if change.needs_revision() => read.required().map(drop),
        Some(revision) if revision != now.revision => Err(control(ControlError::Conflict {
            current: now.revision,
        })),
        _ => Ok(()),
    }
}

/// What the core does with a change: its patch, then the wish.
async fn apply(
    api: &ApiState,
    app: &App,
    id: &str,
    read: IfMatch,
    change: &DownloadChange,
    now: &Snapshot,
) -> Result<(), Problem> {
    let patch = change.patch(now)?;
    if let Some(target) = patch.as_ref().and_then(|patch| patch.target.as_ref()) {
        app.allow(target).await?;
    }
    let patched = patch.is_some();
    if let Some(patch) = patch {
        api.downloads
            .patch(id, patch, read.0)
            .await
            .map_err(control)?;
    }
    if let Some(wish) = change.desired_state {
        let read = read.0.filter(|_| !patched);
        api.downloads.set(id, wish, read).await.map_err(control)?;
    }
    Ok(())
}

/// Changes a download. Plan, extras and target are merged field by field; `null` sets the automatic value.
#[utoipa::path(
    patch,
    path = "/downloads/{id}",
    params(("id" = String, Path), ("If-Match" = Option<String>, Header)),
    request_body = DownloadChange,
    responses(
        (status = 200, description = "Done", body = Download),
        (status = 403, description = "gate.denied", body = ProblemBody),
        (status = 404, description = "download.missing", body = ProblemBody),
        (status = 409, description = "download.not_resumable", body = ProblemBody),
        (status = 412, description = "revision.old", body = ProblemBody),
        (status = 422, description = "folder.not_allowed", body = ProblemBody),
        (status = 428, description = "revision.missing", body = ProblemBody),
    ),
)]
pub(super) async fn change(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    Path(id): Path<String>,
    read: IfMatch,
    body: Bytes,
) -> Result<Response, Problem> {
    let change: DownloadChange = parse(&body)?;
    let now = api.downloads.get(&id).await.ok_or_else(missing)?;
    precondition(read, &change, &now)?;
    let text = change.text()?;
    apply(&api, &app, &id, read, &change, &now).await?;
    if let Some(text) = text {
        save_text(&api.pool, &id, text).await?;
    }
    let after = api.downloads.get(&id).await.ok_or_else(missing)?;
    shown(&api, StatusCode::OK, &after).await
}

/// What happens to the files.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct RemoveQuery {
    /// `trash` or `delete`; without it the file stays.
    files: Option<String>,
}

impl RemoveQuery {
    fn removal(&self) -> Result<Option<Removal>, Problem> {
        match self.files.as_deref() {
            None => Ok(None),
            Some("trash") => Ok(Some(Removal::Trash)),
            Some("delete") => Ok(Some(Removal::Delete)),
            Some(_) => Err(invalid()),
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
        (status = 404, description = "download.missing", body = ProblemBody),
        (status = 412, description = "revision.old", body = ProblemBody),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    Path(id): Path<String>,
    read: IfMatch,
    Query(query): Query<RemoveQuery>,
) -> Result<StatusCode, Problem> {
    let files = query.removal()?;
    let read = read.required()?;
    api.downloads
        .remove(&id, files, Some(read))
        .await
        .map_err(control)?;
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
