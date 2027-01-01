//! `/exports` and `/imports`: the download list written to a file in the download folder, and read
//! again on this or another computer.
//!
//! An import has two steps. `POST /imports` reads the text and changes nothing; the answer is a
//! preview that the engine keeps for one hour. `POST /imports/{id}/applications` adds what the
//! preview holds through the same operation as `POST /operations` with `add`, so a limit of the
//! engine, a gate or a folder that is not allowed answers the same way for every way to add.
use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::multipart::{Field, Multipart};
use axum::extract::{FromRequest, Path, Request, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::{Extension, Json};
use bytes::Bytes;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use utoipa::openapi::schema::{ObjectBuilder, Schema, SchemaType};
use xd_api_kit::{ApiState, Problem};
use xd_core::control::{Downloads, Failure, New, Query, Snapshot};
use xd_core::dedupe::normal;
use xd_core::files::{Files, OnExisting, Place};
use xd_feature_library::{ListItem, Reading, Row, duplicate_flags, inspect, write_csv, write_json};

use super::filter::core_limit;
use super::operations::{add_all, listed, now_ms};
use super::problem::invalid;
use super::support::parse;
use super::time::rfc3339;
use super::wire::{NewDownload, ProblemBody};
use super::{App, DEFAULT_ROOT, OWNER};

/// The name of the bundle that an import of several links makes.
const GROUP_NAME: &str = "Import";

/// The end of a file that is not finished.
const PARTIAL: &str = ".dang-tai";

/// What the list of an import may be written as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Downloads,
    Activity,
}

/// The two file formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Format {
    Json,
    Csv,
}

/// What to export.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ExportBody {
    kind: Kind,
    format: Format,
    /// Only the downloads that this actor added, for example `user` or `extension`.
    #[schema(value_type = String)]
    actor: Option<String>,
    /// Only the downloads that were added at or after this time.
    #[schema(value_type = String, format = DateTime)]
    from: Option<String>,
}

/// Where the file is.
#[derive(Serialize, ToSchema)]
pub(super) struct Exported {
    /// The path below the download folder, with `/` between the parts.
    file: String,
}

/// What an import would do.
#[derive(Serialize, ToSchema)]
pub(super) struct ImportPreview {
    id: String,
    total: u64,
    duplicates: u64,
    invalid: Vec<String>,
    not_supported: Vec<String>,
}

/// What to do with a link that is in the list already.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
enum Duplicates {
    Skip,
    Add,
}

/// The choice of the user.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct Apply {
    duplicates: Duplicates,
}

fn version_one() -> Schema {
    Schema::Object(
        ObjectBuilder::new()
            .schema_type(SchemaType::AnyValue)
            .enum_values(Some([1]))
            .build(),
    )
}

/// The multipart form of `POST /imports`: one part with a file name holds the list.
#[derive(Serialize, ToSchema)]
#[schema(as = ImportUpload)]
struct ImportUploadBody {
    #[schema(value_type = String, format = Binary)]
    file: String,
}

/// The file as the approved description shows it. The text is read by `xd_feature_library`.
#[derive(Serialize, ToSchema)]
#[schema(as = ListFile)]
pub(super) struct ListFileBody {
    #[schema(schema_with = version_one)]
    version: u32,
    items: Vec<ListItemBody>,
}

#[derive(Serialize, ToSchema)]
struct ListItemBody {
    url: String,
    folder: String,
    #[schema(schema_with = super::wire::nullable_string)]
    name: Option<String>,
    plan: super::wire::Plan,
}

fn not_yet(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "operation.invalid").with("field", field)
}

fn import_missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "import.missing")
}

/// A refusal of the reader as the answer of the route.
fn refused(failure: Failure) -> Problem {
    Problem::from_failure(StatusCode::UNPROCESSABLE_ENTITY, failure)
}

fn disk_problem(failure: Failure) -> Problem {
    let status = match failure.code.as_str() {
        "disk.full" => StatusCode::INSUFFICIENT_STORAGE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    Problem::from_failure(status, failure)
}

// ------------------------------------------------------------------- export

/// The downloads of the user, the oldest first, as the rows of a list file. An import adds them in
/// this order, so the list keeps its order on the other computer.
fn rows_of(mut all: Vec<Snapshot>) -> Vec<Row> {
    all.sort_by(|a, b| (a.added_at, &a.id).cmp(&(b.added_at, &b.id)));
    all.into_iter()
        .map(|snapshot| Row {
            item: ListItem {
                url: snapshot.request.link,
                folder: snapshot.target.folder,
                name: snapshot.target.name,
                plan: snapshot.plan,
            },
            size: snapshot.size,
            state: format!("{:?}", snapshot.state).to_lowercase(),
            added_at: rfc3339(snapshot.added_at),
        })
        .collect()
}

/// The downloads that the wish names: the actor added them and the time is not before `from`.
fn chosen(all: Vec<Snapshot>, wish: &ExportBody) -> Result<Vec<Snapshot>, Problem> {
    let from = match &wish.from {
        Some(text) => Some(text.parse::<Timestamp>().map_err(|_| invalid())?),
        None => None,
    };
    let since = from.map_or(i64::MIN, |time| time.as_millisecond());
    Ok(all
        .into_iter()
        .filter(|item| item.added_at >= since)
        .filter(|item| wish.actor.as_ref().is_none_or(|actor| *actor == item.by))
        .collect())
}

fn mine() -> Query {
    Query {
        owner: Some(OWNER.to_owned()),
        limit: core_limit(xd_api_kit::MAX_LIMIT),
        ..Query::default()
    }
}

/// The text of the file. Only link, folder, name and plan leave the engine: the headers, the
/// credential and the proxy of a download are not read here.
fn written(format: Format, rows: &[Row]) -> String {
    match format {
        Format::Json => {
            let items: Vec<ListItem> = rows.iter().map(|row| row.item.clone()).collect();
            write_json(&items)
        }
        Format::Csv => write_csv(rows),
    }
}

/// Writes `text` below the download folder and returns where it went. An unfinished file never has
/// the final name.
async fn put(files: &dyn Files, name: &str, text: String) -> Result<String, Problem> {
    let root = DEFAULT_ROOT.to_owned();
    let part = Place {
        root: root.clone(),
        path: format!("{name}{PARTIAL}"),
    };
    let handle = files
        .create(&part, Some(text.len() as u64))
        .await
        .map_err(disk_problem)?;
    handle
        .write_at(0, Bytes::from(text))
        .await
        .map_err(disk_problem)?;
    handle.sync().await.map_err(disk_problem)?;
    drop(handle);
    let to = Place {
        root,
        path: name.to_owned(),
    };
    let put = files
        .publish(&part, &to, OnExisting::Rename)
        .await
        .map_err(disk_problem)?;
    Ok(put.path)
}

fn file_name(format: Format) -> String {
    let stamp: String = rfc3339(now_ms())
        .chars()
        .take(19)
        .filter(char::is_ascii_digit)
        .collect();
    let end = match format {
        Format::Json => "json",
        Format::Csv => "csv",
    };
    format!("xdownloader-list-{stamp}.{end}")
}

/// Writes the list of downloads to a file in the download folder.
#[utoipa::path(
    post,
    path = "/exports",
    request_body = ExportBody,
    responses(
        (status = 201, description = "Created", body = Exported),
        (
            status = 500,
            description = "disk.failed, disk.denied, disk.folder_missing",
            content_type = "application/problem+json",
            body = ProblemBody,
        ),
        (
            status = 507,
            description = "disk.full",
            content_type = "application/problem+json",
            body = ProblemBody,
        ),
    ),
)]
pub(super) async fn export(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Exported>), Problem> {
    let wish: ExportBody = parse(&body)?;
    if wish.kind == Kind::Activity {
        return Err(not_yet("kind"));
    }
    let all = listed(mine(), api.downloads.as_ref()).await;
    let rows = rows_of(chosen(all, &wish)?);
    let text = written(wish.format, &rows);
    let file = put(app.files.as_ref(), &file_name(wish.format), text).await?;
    Ok((StatusCode::CREATED, Json(Exported { file })))
}

// ------------------------------------------------------------------- import

/// The normal form of every link that the list has.
async fn known(downloads: &dyn Downloads) -> HashSet<String> {
    let all = listed(mine(), downloads).await;
    all.iter().map(|item| normal(&item.request.link)).collect()
}

/// The download of one item, checked like every download that is added.
async fn one(app: &App, item: &ListItem) -> Result<New, Problem> {
    let link: NewDownload = serde_json::from_value(json!({
        "url": item.url,
        "target": { "folder": item.folder, "name": item.name },
        "plan": item.plan,
    }))
    .map_err(|_| invalid())?;
    let new = link.build()?;
    app.allow(&new.target).await?;
    Ok(new)
}

/// The downloads that can be added, and what is said about each item that cannot.
async fn built(app: &App, reading: &Reading) -> (Vec<New>, Vec<String>) {
    let (mut ready, mut invalid) = (Vec::new(), reading.invalid.clone());
    for (item, place) in reading.file.items.iter().zip(&reading.places) {
        match one(app, item).await {
            Ok(new) => ready.push(new),
            Err(problem) => invalid.push(format!("{place}: {}", problem.code)),
        }
    }
    (ready, invalid)
}

fn flags(known: &mut HashSet<String>, items: &[New]) -> Vec<bool> {
    duplicate_flags(known, items.iter().map(|new| new.request.link.as_str()))
}

/// The text of the list, from the raw body or from the one file part of a multipart upload. Both
/// are read with the same size limit, and both go on to the same reader.
async fn list_bytes(request: Request) -> Result<Bytes, Problem> {
    let multipart = request
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|kind| kind.to_str().ok())
        .is_some_and(|kind| {
            kind.trim_start()
                .to_ascii_lowercase()
                .starts_with("multipart/")
        });
    if !multipart {
        return Bytes::from_request(request, &())
            .await
            .map_err(|_| invalid_import());
    }
    let mut upload = Multipart::from_request(request, &())
        .await
        .map_err(|_| invalid_import())?;
    let mut file = None;
    while let Some(field) = upload.next_field().await.map_err(|_| invalid_import())? {
        if is_file(&field) {
            if file.is_some() {
                return Err(invalid_import());
            }
            file = Some(field.bytes().await.map_err(|_| invalid_import())?);
        }
    }
    file.ok_or_else(invalid_import)
}

/// A part that carries a file name is the file; the other fields of a form are not read.
fn is_file(field: &Field<'_>) -> bool {
    field.file_name().is_some()
}

fn invalid_import() -> Problem {
    refused(Failure::new("import.invalid"))
}

/// Reads a file and shows what adding it would do. Nothing is changed.
///
/// The body is the JSON of a list file, or text: CSV with the header `url,folder,name,...`, or one
/// link per line. A `multipart/form-data` upload with one file part is read the same way: the
/// file is the list.
#[utoipa::path(
    post,
    path = "/imports",
    request_body(content(
        (ListFileBody = "application/json"),
        (String = "text/csv"),
        (String = "text/plain"),
        (ImportUploadBody = "multipart/form-data"),
    )),
    responses(
        (status = 201, description = "Created", body = ImportPreview),
        (status = 422, description = "import.newer, import.invalid", body = ProblemBody),
    ),
)]
pub(super) async fn preview(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    request: Request,
) -> Result<(StatusCode, Json<ImportPreview>), Problem> {
    let body = list_bytes(request).await?;
    let text = std::str::from_utf8(&body).map_err(|_| invalid_import())?;
    let reading = inspect(text, super::batch::LIMIT).map_err(refused)?;
    let (ready, invalid) = built(&app, &reading).await;
    let mut others = known(api.downloads.as_ref()).await;
    let duplicates = flags(&mut others, &ready).into_iter().filter(|same| *same);
    let answer = ImportPreview {
        id: super::operations::new_id("imp_"),
        total: ready.len() as u64,
        duplicates: duplicates.count() as u64,
        invalid,
        not_supported: reading.not_supported,
    };
    app.imports.put(answer.id.clone(), Arc::new(ready));
    Ok((StatusCode::CREATED, Json(answer)))
}

/// What is left of `items` when the links that are in the list now, or came before, are dropped.
async fn fresh(downloads: &dyn Downloads, items: &[New]) -> Vec<New> {
    let mut others = known(downloads).await;
    let same = flags(&mut others, items);
    items
        .iter()
        .zip(same)
        .filter(|(_, same)| !same)
        .map(|(new, _)| new.clone())
        .collect()
}

/// Adds what a preview holds, as one operation. The preview is used up.
#[utoipa::path(
    post,
    path = "/imports/{id}/applications",
    params(("id" = String, Path)),
    request_body = Apply,
    responses(
        (status = 202, description = "Accepted, still running", body = super::operations::Operation),
        (status = 404, description = "import.missing", body = ProblemBody),
    ),
)]
pub(super) async fn apply(
    State(api): State<ApiState>,
    Extension(app): Extension<Arc<App>>,
    Path(id): Path<String>,
    body: Bytes,
) -> Result<Response, Problem> {
    let wish: Apply = parse(&body)?;
    let held = app.imports.get(&id).ok_or_else(import_missing)?;
    let chosen = match wish.duplicates {
        Duplicates::Add => held.to_vec(),
        Duplicates::Skip => fresh(api.downloads.as_ref(), &held).await,
    };
    let urls: Vec<String> = chosen.iter().map(|new| new.request.link.clone()).collect();
    let group = super::batch::shared_group(&api.pool, &None, &urls, GROUP_NAME).await?;
    let chosen = chosen
        .into_iter()
        .map(|new| New {
            group: group.clone(),
            ..new
        })
        .collect();
    let answer = add_all(&api, &app, chosen).await?;
    app.imports.take(&id);
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_507_and_any_other_failure_of_the_disk_is_500() {
        let full = disk_problem(Failure::new("disk.full").with("missing_bytes", 5));
        assert_eq!(full.status, StatusCode::INSUFFICIENT_STORAGE);
        assert_eq!(full.values["missing_bytes"], "5");
        let other = disk_problem(Failure::new("disk.failed"));
        assert_eq!(other.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(other.code, "disk.failed");
    }
}
