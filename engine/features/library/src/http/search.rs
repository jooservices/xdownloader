use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{ApiState, Problem, Routes};

use crate::parse;
use crate::store;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct SavedFilter {
    id: String,
    name: String,
    filter: String,
    pinned: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct NewFilter {
    name: String,
    filter: String,
    pinned: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct FilterChange {
    name: Option<String>,
    filter: Option<String>,
    pinned: Option<bool>,
}

fn id() -> String {
    let part = RandomState::new().build_hasher().finish();
    format!("sf_{part:016x}")
}

fn invalid(field: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "filter.invalid")
        .with("field", field)
        .with("name", field)
}

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "filter.missing")
}

fn saved(row: (String, String, String, bool)) -> SavedFilter {
    let (id, name, filter, pinned) = row;
    SavedFilter {
        id,
        name,
        filter,
        pinned,
    }
}

/// Saved filters in their creation order.
#[utoipa::path(
    get,
    path = "/saved-filters",
    operation_id = "getSavedFilters",
    tag = "saved-filters",
    responses((status = 200, body = Vec<SavedFilter>)),
)]
async fn list(State(api): State<ApiState>) -> Result<Json<Vec<SavedFilter>>, Problem> {
    Ok(Json(
        store::all_filters(&api.pool)
            .await?
            .into_iter()
            .map(saved)
            .collect(),
    ))
}

/// Creates a named filter after checking the API grammar.
#[utoipa::path(
    post,
    path = "/saved-filters",
    operation_id = "postSavedFilters",
    tag = "saved-filters",
    request_body = NewFilter,
    responses(
        (status = 201, body = SavedFilter),
        (status = 422, description = "filter.invalid", body = Problem),
    ),
)]
async fn add(
    State(api): State<ApiState>,
    body: Bytes,
) -> Result<(StatusCode, Json<SavedFilter>), Problem> {
    let input: NewFilter = serde_json::from_slice(&body).map_err(|_| invalid("filter"))?;
    let clauses = parse(&input.filter).map_err(|field| invalid(&field))?;
    if let Some(name) = clauses.iter().find_map(unavailable) {
        return Err(invalid(name));
    }
    let filter_id = id();
    store::add_filter(
        &api.pool,
        &filter_id,
        &input.name,
        &input.filter,
        input.pinned,
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(SavedFilter {
            id: filter_id,
            name: input.name,
            filter: input.filter,
            pinned: input.pinned,
        }),
    ))
}

fn unavailable(clause: &crate::Clause) -> Option<&'static str> {
    match clause {
        crate::Clause::Meaning(_) => Some("meaning"),
        crate::Clause::Tag(_) => Some("tag"),
        crate::Clause::Kind(_) => Some("kind"),
        crate::Clause::Missing(_) => Some("missing"),
        crate::Clause::Site(_)
        | crate::Clause::State(_)
        | crate::Clause::Queue(_)
        | crate::Clause::Group(_)
        | crate::Clause::SizeFrom(_)
        | crate::Clause::SizeTo(_)
        | crate::Clause::AddedWithin(_)
        | crate::Clause::Duplicate(_) => None,
    }
}

/// Changes only the fields in the request.
#[utoipa::path(
    patch,
    path = "/saved-filters/{id}",
    operation_id = "patchSavedFiltersById",
    tag = "saved-filters",
    params(("id" = String, Path)),
    request_body = FilterChange,
    responses(
        (status = 200, body = SavedFilter),
        (status = 404, description = "filter.missing", body = Problem),
    ),
)]
async fn change(
    State(api): State<ApiState>,
    Path(filter_id): Path<String>,
    body: Bytes,
) -> Result<Json<SavedFilter>, Problem> {
    let change: FilterChange = serde_json::from_slice(&body).map_err(|_| invalid("filter"))?;
    if let Some(filter) = change.filter.as_deref() {
        let clauses = parse(filter).map_err(|field| invalid(&field))?;
        if let Some(name) = clauses.iter().find_map(unavailable) {
            return Err(invalid(name));
        }
    }
    if !store::change_filter(
        &api.pool,
        &filter_id,
        change.name.as_deref(),
        change.filter.as_deref(),
        change.pinned,
    )
    .await?
    {
        return Err(missing());
    }
    let row = store::all_filters(&api.pool)
        .await?
        .into_iter()
        .find(|row| row.0 == filter_id)
        .ok_or_else(missing)?;
    Ok(Json(saved(row)))
}

/// Removes a saved filter.
#[utoipa::path(
    delete,
    path = "/saved-filters/{id}",
    operation_id = "deleteSavedFiltersById",
    tag = "saved-filters",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 404, description = "filter.missing", body = Problem),
    ),
)]
async fn remove(
    State(api): State<ApiState>,
    Path(filter_id): Path<String>,
) -> Result<StatusCode, Problem> {
    store::delete_filter(&api.pool, &filter_id)
        .await?
        .then_some(StatusCode::NO_CONTENT)
        .ok_or_else(missing)
}

pub(super) fn routes() -> Routes {
    let router = OpenApiRouter::new()
        .routes(routes!(list, add))
        .routes(routes!(change, remove));
    Routes {
        module: crate::MODULE,
        router,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn fields_with_current_data_are_available() {
        for clause in [
            crate::Clause::Site("site".into()),
            crate::Clause::State(Vec::new()),
            crate::Clause::Queue("queue".into()),
            crate::Clause::Group("group".into()),
            crate::Clause::SizeFrom(1),
            crate::Clause::SizeTo(2),
            crate::Clause::AddedWithin(Duration::from_secs(1)),
            crate::Clause::Duplicate(true),
        ] {
            assert_eq!(unavailable(&clause), None);
        }
    }
}
