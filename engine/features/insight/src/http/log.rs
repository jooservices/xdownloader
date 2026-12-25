//! `GET /downloads/{id}/log`: what happened to a download.
use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use utoipa::openapi::schema::{ObjectBuilder, OneOfBuilder, Schema, Type};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{Actor, ApiState, Guarded, Problem, Role, Routes, may};

use crate::domain::moment::rfc3339;
use crate::store::log::{Entry, read};

/// The query of the route.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct Cursor {
    cursor: Option<String>,
}

fn nullable_string() -> Schema {
    let value = ObjectBuilder::new().schema_type(Type::String);
    let null = ObjectBuilder::new().schema_type(Type::Null);
    Schema::OneOf(OneOfBuilder::new().item(value).item(null).build())
}

/// One line of the diary.
#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct LogEntry {
    /// When it happened last, RFC 3339 in UTC.
    pub at: String,
    /// How many equal entries came within 10 seconds.
    pub count: i64,
    /// What happened.
    pub code: String,
    /// Values of the code; links are hidden.
    pub values: BTreeMap<String, String>,
}

/// One page of the diary.
#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct LogBody {
    /// The entries, oldest first.
    pub items: Vec<LogEntry>,
    /// The cursor of the next page, `null` at the end.
    #[schema(schema_with = nullable_string)]
    pub next: Option<String>,
}

fn shown(entry: Entry) -> LogEntry {
    LogEntry {
        at: rfc3339(entry.at),
        count: entry.count,
        code: entry.code,
        values: entry.values,
    }
}

/// What happened to a download.
#[utoipa::path(
    get,
    path = "/downloads/{id}/log",
    params(("id" = String, Path), Cursor),
    responses((status = 200, description = "Done", body = LogBody))
)]
async fn get_log(
    actor: Actor,
    State(api): State<ApiState>,
    Path(id): Path<String>,
    Query(query): Query<Cursor>,
) -> Result<Json<LogBody>, Problem> {
    let missing = || Problem::new(StatusCode::NOT_FOUND, "download.missing");
    let download = api.downloads.get(&id).await.ok_or_else(missing)?;
    may(&actor, Role::Viewer, Some(&download.owner))?;
    let page = read(&api.pool, &id, query.cursor.as_deref()).await?;
    Ok(Json(LogBody {
        items: page.items.into_iter().map(shown).collect(),
        next: page.next,
    }))
}

/// The routes of the feature with the role that each needs.
pub fn routes() -> Guarded {
    Guarded {
        routes: Routes {
            module: "insight",
            router: OpenApiRouter::new().routes(routes!(get_log)),
        },
        needs: BTreeMap::from([((Method::GET, "/downloads/{id}/log"), Role::Viewer)]),
    }
}
