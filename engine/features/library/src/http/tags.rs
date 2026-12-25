//! `/tags`: the tags of all downloads with their counts, and taking a tag off all of them.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{Actor, ApiState, Problem, Role, Routes, may};

use crate::store::{Tag, clean_tag, tag_counts, untag};

/// Every tag with the number of downloads that have it, by name.
#[utoipa::path(
    get,
    path = "/tags",
    responses(
        (status = 200, description = "Done", body = Vec<Tag>),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
    ),
)]
pub(super) async fn list(State(api): State<ApiState>) -> Result<Json<Vec<Tag>>, Problem> {
    Ok(Json(tag_counts(&api.pool).await?))
}

/// Takes the tag off all downloads. The downloads stay.
#[utoipa::path(
    delete,
    path = "/tags/{name}",
    params(("name" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "access.no_key", body = Problem),
        (status = 403, description = "access.denied", body = Problem),
        (status = 404, description = "tag.missing", body = Problem),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    actor: Actor,
    Path(name): Path<String>,
) -> Result<StatusCode, Problem> {
    may(&actor, Role::Admin, None)?;
    let gone = match clean_tag(&name) {
        Some(tag) => untag(&api.pool, &tag).await?,
        None => false,
    };
    if gone {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(Problem::new(StatusCode::NOT_FOUND, "tag.missing"))
    }
}

/// The routes of `/tags`, as part of the module `library`, without the `/api/v1` prefix.
#[must_use]
pub fn tags_routes() -> Routes {
    Routes {
        module: crate::MODULE,
        router: OpenApiRouter::new()
            .routes(routes!(list))
            .routes(routes!(remove)),
    }
}
