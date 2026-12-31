//! `/groups`: bundles of many files with one name, one progress and one switch.

use std::collections::BTreeSet;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa::openapi::schema::{ObjectBuilder, OneOfBuilder, Schema, Type};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{Actor, ApiState, Problem, Role, Routes, may};
use xd_core::control::{Desired, Downloads, Patch, Query, Snapshot, State as DownloadState};

use crate::store::{GroupRow, all_groups, delete_group, insert_group, one_group, rename_group};

/// What the user wants for the bundle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum DesiredState {
    Running,
    Paused,
}

impl From<DesiredState> for Desired {
    fn from(value: DesiredState) -> Self {
        match value {
            DesiredState::Running => Self::Running,
            DesiredState::Paused => Self::Paused,
        }
    }
}

fn nullable_int() -> Schema {
    let value = ObjectBuilder::new().schema_type(Type::Integer);
    let null = ObjectBuilder::new().schema_type(Type::Null);
    Schema::OneOf(OneOfBuilder::new().item(value).item(null).build())
}

/// One bundle of downloads, as the REST API returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Group {
    pub id: String,
    pub name: String,
    pub desired_state: DesiredState,
    pub done: u64,
    #[schema(schema_with = nullable_int)]
    pub size: Option<u64>,
    pub files: u64,
    pub failed: u64,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewGroup {
    name: String,
    #[serde(default)]
    ids: Vec<String>,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct GroupChange {
    #[schema(value_type = String)]
    name: Option<String>,
    #[schema(value_type = DesiredState)]
    desired_state: Option<DesiredState>,
}

/// Combined progress of a slice of downloads: total bytes done and total size, or `None` while
/// any download has an unknown size.
#[must_use]
pub fn progress(items: &[Snapshot]) -> (u64, Option<u64>) {
    let done = items
        .iter()
        .fold(0_u64, |sum, item| sum.saturating_add(item.done));
    let size = items
        .iter()
        .try_fold(0_u64, |sum, item| item.size.map(|s| sum.saturating_add(s)));
    (done, size)
}

fn desired_state(items: &[Snapshot]) -> DesiredState {
    let has_unfinished = items
        .iter()
        .any(|item| item.state != DownloadState::Completed);
    let all_paused = items
        .iter()
        .filter(|item| item.state != DownloadState::Completed)
        .all(|item| item.desired == Desired::Paused);
    if has_unfinished && all_paused {
        DesiredState::Paused
    } else {
        DesiredState::Running
    }
}

fn build_group(row: GroupRow, items: &[Snapshot]) -> Group {
    let (done, size) = progress(items);
    let failed = items
        .iter()
        .filter(|item| item.state == DownloadState::Failed)
        .count() as u64;
    Group {
        id: row.id,
        name: row.name,
        desired_state: desired_state(items),
        done,
        size,
        files: items.len() as u64,
        failed,
    }
}

fn new_id() -> String {
    let part = || RandomState::new().build_hasher().finish();
    format!("grp_{:016x}{:016x}", part(), part())
}

/// Stores a new bundle for `owner` and returns its id.
///
/// # Errors
/// The error of the store.
pub async fn open_group(
    pool: &xd_store_kit::Pool,
    owner: &str,
    name: &str,
) -> Result<String, xd_store_kit::StoreError> {
    let id = new_id();
    insert_group(
        pool,
        &GroupRow {
            id: id.clone(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        },
    )
    .await?;
    Ok(id)
}

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "group.missing")
}

fn download_missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "download.missing")
}

fn invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "setting.invalid").with("field", field)
}

fn parse_body<T: serde::de::DeserializeOwned>(bytes: &Bytes) -> Result<T, Problem> {
    serde_json::from_slice(bytes).map_err(|_| invalid("body"))
}

fn clean_name(raw: &str) -> Result<String, Problem> {
    let name = raw.trim().to_owned();
    if name.is_empty() {
        return Err(invalid("name"));
    }
    Ok(name)
}

fn unique_ids(ids: Vec<String>) -> Vec<String> {
    let mut seen = BTreeSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

async fn group_items(downloads: &dyn Downloads, group_id: &str) -> Vec<Snapshot> {
    let mut items = Vec::new();
    let mut after = None;
    loop {
        let page = downloads
            .list(Query {
                group: Some(group_id.to_owned()),
                after: after.take(),
                limit: 500,
                ..Query::default()
            })
            .await;
        items.extend(page.items);
        match page.next {
            Some(next) => after = Some(next),
            None => return items,
        }
    }
}

async fn owned_group(api: &ApiState, actor: &Actor, id: &str) -> Result<GroupRow, Problem> {
    let row = one_group(&api.pool, id).await?.ok_or_else(missing)?;
    if actor.role < Role::Admin && row.owner != actor.user {
        return Err(missing());
    }
    Ok(row)
}

async fn check_ids(
    downloads: &dyn Downloads,
    actor: &Actor,
    ids: &[String],
) -> Result<(), Problem> {
    for id in ids {
        let snap = downloads.get(id).await.ok_or_else(download_missing)?;
        may(actor, Role::Member, Some(&snap.owner))?;
    }
    Ok(())
}

async fn set_group(
    downloads: &dyn Downloads,
    ids: &[String],
    group: Option<String>,
) -> Result<(), Problem> {
    for id in ids {
        let patch = Patch {
            group: Some(group.clone()),
            ..Patch::default()
        };
        downloads
            .patch(id, patch, None)
            .await
            .map_err(Problem::from)?;
    }
    Ok(())
}

async fn apply_wish(
    downloads: &dyn Downloads,
    items: &[Snapshot],
    wish: Desired,
) -> Result<(), Problem> {
    for item in items
        .iter()
        .filter(|entry| entry.state != DownloadState::Completed)
    {
        downloads
            .set(&item.id, wish, None)
            .await
            .map_err(Problem::from)?;
    }
    Ok(())
}

/// Every bundle visible to the caller, with its combined progress and failure count.
#[utoipa::path(
    get,
    path = "/groups",
    operation_id = "getGroups",
    tag = "groups",
    responses(
        (status = 200, description = "Done", body = Vec<Group>),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
    ),
)]
pub(super) async fn list(
    State(api): State<ApiState>,
    actor: Actor,
) -> Result<Json<Vec<Group>>, Problem> {
    may(&actor, Role::Viewer, None)?;
    let owner = (actor.role < Role::Admin).then_some(actor.user.as_str());
    let rows = all_groups(&api.pool, owner).await?;
    let mut groups = Vec::with_capacity(rows.len());
    for row in rows {
        let items = group_items(api.downloads.as_ref(), &row.id).await;
        groups.push(build_group(row, &items));
    }
    Ok(Json(groups))
}

/// Creates a bundle and optionally assigns existing downloads to it.
#[utoipa::path(
    post,
    path = "/groups",
    operation_id = "postGroups",
    tag = "groups",
    request_body = NewGroup,
    responses(
        (status = 201, description = "Created", body = Group),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
    ),
)]
pub(super) async fn add(
    State(api): State<ApiState>,
    actor: Actor,
    bytes: Bytes,
) -> Result<(StatusCode, Json<Group>), Problem> {
    may(&actor, Role::Member, None)?;
    let input: NewGroup = parse_body(&bytes)?;
    let name = clean_name(&input.name)?;
    let ids = unique_ids(input.ids);
    check_ids(api.downloads.as_ref(), &actor, &ids).await?;
    let row = GroupRow {
        id: new_id(),
        owner: actor.user,
        name,
    };
    insert_group(&api.pool, &row).await?;
    if let Err(err) = set_group(api.downloads.as_ref(), &ids, Some(row.id.clone())).await {
        let _ = delete_group(&api.pool, &row.id).await;
        return Err(err);
    }
    let items = group_items(api.downloads.as_ref(), &row.id).await;
    Ok((StatusCode::CREATED, Json(build_group(row, &items))))
}

/// Renames a bundle and/or applies a desired state change to all of its non-completed files.
#[utoipa::path(
    patch,
    path = "/groups/{id}",
    operation_id = "patchGroupsById",
    tag = "groups",
    params(("id" = String, Path)),
    request_body = GroupChange,
    responses(
        (status = 200, description = "Done", body = Group),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 404, description = "group.missing", body = Problem),
    ),
)]
pub(super) async fn change(
    State(api): State<ApiState>,
    actor: Actor,
    Path(id): Path<String>,
    bytes: Bytes,
) -> Result<Json<Group>, Problem> {
    may(&actor, Role::Member, None)?;
    let mut row = owned_group(&api, &actor, &id).await?;
    let input: GroupChange = parse_body(&bytes)?;
    let renamed = input.name.as_deref().map(clean_name).transpose()?;
    if let Some(name) = renamed {
        rename_group(&api.pool, &row.id, &name).await?;
        row.name = name;
    }
    if let Some(wish) = input.desired_state {
        let items = group_items(api.downloads.as_ref(), &row.id).await;
        apply_wish(api.downloads.as_ref(), &items, wish.into()).await?;
    }
    let items = group_items(api.downloads.as_ref(), &row.id).await;
    Ok(Json(build_group(row, &items)))
}

/// Removes a bundle while keeping all of its downloads.
#[utoipa::path(
    delete,
    path = "/groups/{id}",
    operation_id = "deleteGroupsById",
    tag = "groups",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 404, description = "group.missing", body = Problem),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    actor: Actor,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    may(&actor, Role::Member, None)?;
    let row = owned_group(&api, &actor, &id).await?;
    let ids: Vec<String> = group_items(api.downloads.as_ref(), &row.id)
        .await
        .into_iter()
        .map(|item| item.id)
        .collect();
    set_group(api.downloads.as_ref(), &ids, None).await?;
    delete_group(&api.pool, &row.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The routes of `/groups` and `/groups/{id}`, as part of the module `library`, without the
/// `/api/v1` prefix.
#[must_use]
pub fn groups_routes() -> Routes {
    Routes {
        module: crate::MODULE,
        router: OpenApiRouter::new()
            .routes(routes!(list, add))
            .routes(routes!(change, remove)),
    }
}
