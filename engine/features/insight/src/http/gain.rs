//! `GET /downloads/{id}/gain`: what the other lanes brought.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::Path;
use axum::http::{Method, StatusCode};
use axum::{Extension, Json};
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::{router::OpenApiRouter, routes};
use xd_api_kit::{Actor, Guarded, Problem, Role, Routes, may};

use crate::domain::gain::{LaneShare, gain};

/// What was measured for one finished download.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Measured {
    /// The user who owns the download.
    pub owner: String,
    /// What every lane loaded.
    pub shares: Vec<LaneShare>,
    /// The name of the main lane.
    pub main: String,
    /// The time of the whole download.
    pub total: Duration,
}

/// Where the measurements per lane are kept.
#[async_trait]
pub trait Measures: Send + Sync {
    /// The measurements of a download, or `None` when there is no such download.
    async fn measured(&self, id: &str) -> Option<Measured>;
}

/// The answer.
#[derive(Debug, PartialEq, Eq, Serialize, ToSchema)]
pub struct GainBody {
    /// Bytes per second of the main lane.
    pub main_bytes_per_sec: u64,
    /// Bytes per second of all lanes.
    pub all_bytes_per_sec: u64,
    /// Seconds that the other lanes saved, rounded.
    pub saved_seconds: u64,
}

fn rounded(time: Duration) -> u64 {
    (time + Duration::from_millis(500)).as_secs()
}

/// The answer for a measured download.
///
/// # Errors
/// 404 `gain.one_lane` when one lane did the work or the gain cannot be told.
pub fn body(measured: &Measured) -> Result<GainBody, Problem> {
    gain(&measured.shares, &measured.main, measured.total)
        .map(|g| GainBody {
            main_bytes_per_sec: g.main_bytes_per_sec,
            all_bytes_per_sec: g.all_bytes_per_sec,
            saved_seconds: rounded(g.saved),
        })
        .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "gain.one_lane"))
}

/// What the other lanes brought.
#[utoipa::path(
    get,
    path = "/downloads/{id}/gain",
    params(("id" = String, Path)),
    responses((status = 200, body = GainBody))
)]
async fn get_gain(
    actor: Actor,
    Extension(measures): Extension<Arc<dyn Measures>>,
    Path(id): Path<String>,
) -> Result<Json<GainBody>, Problem> {
    let missing = || Problem::new(StatusCode::NOT_FOUND, "download.missing");
    let measured = measures.measured(&id).await.ok_or_else(missing)?;
    may(&actor, Role::Viewer, Some(&measured.owner))?;
    body(&measured).map(Json)
}

/// The routes of the feature with the role that each needs.
pub fn routes(measures: Arc<dyn Measures>) -> Guarded {
    let router = OpenApiRouter::new()
        .routes(routes!(get_gain))
        .layer(Extension(measures));
    Guarded {
        routes: Routes {
            module: "insight",
            router,
        },
        needs: BTreeMap::from([((Method::GET, "/downloads/{id}/gain"), Role::Viewer)]),
    }
}
