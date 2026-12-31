//! `/categories`: the user lists, adds, changes and takes away categories.
//!
//! A category sends the files of some sites and endings to a folder below an allowed folder.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{Actor, ApiState, Problem, Role, Routes, may};
use xd_platform_files::DiskFiles;

use crate::category_store::{self, Deleted};
use crate::domain::category::CategoryRow;
use crate::domain::pattern::{Words, expand};

/// What a new category needs.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Input {
    name: String,
    extensions: Vec<String>,
    sites: Vec<String>,
    root: String,
    pattern: String,
    position: u32,
}

/// The fields that change; the others stay.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Change {
    #[schema(value_type = String)]
    name: Option<String>,
    #[schema(value_type = Vec<String>)]
    extensions: Option<Vec<String>>,
    #[schema(value_type = Vec<String>)]
    sites: Option<Vec<String>>,
    #[schema(value_type = String)]
    root: Option<String>,
    #[schema(value_type = String)]
    pattern: Option<String>,
    #[schema(value_type = u32)]
    position: Option<u32>,
}

fn invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "category.invalid").with("field", field)
}

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "category.missing")
}

/// A new id: `c_` and 8 hexadecimal digits from the random keys of the system.
fn new_id() -> String {
    let part = RandomState::new().build_hasher().finish();
    format!("c_{:08x}", part & 0xffff_ffff)
}

/// The words of a pattern for a test of the pattern.
fn sample() -> Words {
    let text = |value: &str| value.to_owned();
    Words {
        kind: text("Video"),
        year: text("2027"),
        month: text("01"),
        site: text("example.org"),
        name: text("clip.mp4"),
    }
}

/// Endings without the dot, in lower case; a sign of a path is no ending.
fn endings(list: &[String]) -> Option<Vec<String>> {
    list.iter()
        .map(|text| text.trim().trim_start_matches('.').to_lowercase())
        .map(|text| (!text.is_empty() && !text.contains(['/', '\\', '.'])).then_some(text))
        .collect()
}

/// Hosts in lower case; a link or a path is no site.
fn hosts(list: &[String]) -> Option<Vec<String>> {
    list.iter()
        .map(|text| text.trim().to_lowercase())
        .map(|text| (!text.is_empty() && !text.contains(['/', '\\', ':', ' '])).then_some(text))
        .collect()
}

fn allowed(files: &DiskFiles, root: &str) -> bool {
    files.roots().iter().any(|(id, _)| id == root)
}

/// The category with every field checked; the first field that is wrong is named.
fn checked(files: &DiskFiles, mut category: CategoryRow) -> Result<CategoryRow, Problem> {
    category.name = category.name.trim().to_owned();
    if category.name.is_empty() {
        return Err(invalid("name"));
    }
    category.extensions = endings(&category.extensions).ok_or_else(|| invalid("extensions"))?;
    category.sites = hosts(&category.sites).ok_or_else(|| invalid("sites"))?;
    if !allowed(files, &category.root) {
        return Err(invalid("root"));
    }
    expand(&category.pattern, &sample()).map_err(|_| invalid("pattern"))?;
    Ok(category)
}

fn body<T: for<'a> Deserialize<'a>>(bytes: &Bytes) -> Result<T, Problem> {
    serde_json::from_slice(bytes).map_err(|_| invalid("body"))
}

fn put(category: CategoryRow, change: Change) -> CategoryRow {
    CategoryRow {
        id: category.id,
        name: change.name.unwrap_or(category.name),
        extensions: change.extensions.unwrap_or(category.extensions),
        sites: change.sites.unwrap_or(category.sites),
        root: change.root.unwrap_or(category.root),
        pattern: change.pattern.unwrap_or(category.pattern),
        position: change.position.unwrap_or(category.position),
    }
}

/// Every category, by position.
#[utoipa::path(
    get,
    path = "/categories",
    responses(
        (status = 200, description = "Done", body = Vec<CategoryRow>),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
    ),
)]
pub(super) async fn list(State(api): State<ApiState>) -> Result<Json<Vec<CategoryRow>>, Problem> {
    Ok(Json(category_store::all(&api.pool).await?))
}

/// Adds a category.
#[utoipa::path(
    post,
    path = "/categories",
    request_body = Input,
    responses(
        (status = 201, description = "Created", body = CategoryRow),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 422, description = "category.invalid {field}", body = Problem),
    ),
)]
pub(super) async fn add(
    State(api): State<ApiState>,
    Extension(files): Extension<Arc<DiskFiles>>,
    actor: Actor,
    bytes: Bytes,
) -> Result<(StatusCode, Json<CategoryRow>), Problem> {
    may(&actor, Role::Admin, None)?;
    let input: Input = body(&bytes)?;
    let category = checked(
        &files,
        CategoryRow {
            id: new_id(),
            name: input.name,
            extensions: input.extensions,
            sites: input.sites,
            root: input.root,
            pattern: input.pattern,
            position: input.position,
        },
    )?;
    category_store::save(&api.pool, &category).await?;
    Ok((StatusCode::CREATED, Json(category)))
}

/// Changes some fields of a category.
#[utoipa::path(
    patch,
    path = "/categories/{id}",
    params(("id" = String, Path)),
    request_body = Change,
    responses(
        (status = 200, description = "Done", body = CategoryRow),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 404, description = "category.missing", body = Problem),
        (status = 422, description = "category.invalid {field}", body = Problem),
    ),
)]
pub(super) async fn change(
    State(api): State<ApiState>,
    Extension(files): Extension<Arc<DiskFiles>>,
    actor: Actor,
    Path(id): Path<String>,
    bytes: Bytes,
) -> Result<Json<CategoryRow>, Problem> {
    may(&actor, Role::Admin, None)?;
    let found = category_store::one(&api.pool, &id)
        .await?
        .ok_or_else(missing)?;
    let category = checked(&files, put(found, body(&bytes)?))?;
    category_store::save(&api.pool, &category).await?;
    Ok(Json(category))
}

/// Takes a category away. The files stay where they are.
#[utoipa::path(
    delete,
    path = "/categories/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 409, description = "category.last", body = Problem),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    actor: Actor,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    may(&actor, Role::Admin, None)?;
    match category_store::delete(&api.pool, &id).await? {
        Deleted::Done => Ok(StatusCode::NO_CONTENT),
        Deleted::Last => Err(Problem::new(StatusCode::CONFLICT, "category.last")),
    }
}

/// The routes of `/categories`, as part of the module `library`, without the `/api/v1` prefix.
/// `files` holds the folders a category may use.
#[must_use]
pub fn categories_routes(files: Arc<DiskFiles>) -> Routes {
    let router = OpenApiRouter::new()
        .routes(routes!(list, add))
        .routes(routes!(change, remove))
        .layer(Extension(files));
    Routes {
        module: crate::MODULE,
        router,
    }
}
