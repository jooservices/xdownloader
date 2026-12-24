//! `GET /stats`: how much was loaded, from where and over which lane.
use std::collections::BTreeMap;
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::{Extension, Json};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{ApiState, Guarded, Problem, Role, Routes};

use crate::app::stats::{DEFAULT_DAYS, Facts, MOST_DAYS, Stats, report};

/// The query of the route.
#[derive(Deserialize, IntoParams)]
struct Period {
    days: Option<String>,
}

/// The number of days asked for.
///
/// # Errors
/// 422 `stats.range` when it is not a whole number from 1 to 366.
fn days(asked: Option<&str>) -> Result<i64, Problem> {
    let range = || Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "stats.range");
    let Some(text) = asked else {
        return Ok(DEFAULT_DAYS);
    };
    text.parse::<i64>()
        .ok()
        .filter(|n| (1..=MOST_DAYS).contains(n))
        .ok_or_else(range)
}

/// How much was loaded, from where and over which lane.
#[utoipa::path(
    get,
    path = "/stats",
    params(Period),
    responses((status = 200, description = "Done", body = Stats))
)]
async fn get_stats(
    State(api): State<ApiState>,
    Extension(facts): Extension<Arc<dyn Facts>>,
    Query(query): Query<Period>,
) -> Result<Json<Stats>, Problem> {
    let days = days(query.days.as_deref())?;
    Ok(Json(report(&api.pool, &*facts, days).await?))
}

/// The routes of the feature with the role that each needs.
pub fn routes(facts: Arc<dyn Facts>) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(get_stats))
        .layer(Extension(facts));
    Guarded {
        routes: Routes {
            module: "insight",
            router,
        },
        needs: BTreeMap::from([((Method::GET, "/stats"), Role::Viewer)]),
    }
}
