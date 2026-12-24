//! `/backups` and `/health`: the copies of the download list, and the answer of an engine whose
//! database cannot be used. A damaged engine serves only these routes; every other path answers
//! `engine.not_ready` with the part `store`.
use std::path::PathBuf;
use std::sync::Arc;

use axum::http::StatusCode;
use axum::routing::any;
use axum::{Extension, Json, Router, extract::Path};
use serde::Serialize;
use tokio::sync::Notify;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{ApiState, Problem, Routes};
use xd_store_kit::{Pool, Saved};

use super::time::rfc3339;
use super::wire::ProblemBody;

/// The copies that stay.
pub const KEEP: usize = 7;

const PREFIX: &str = "/api/v1";

/// What the routes of the copies need: the folder, and the database when it works.
pub struct Backups {
    folder: PathBuf,
    database: PathBuf,
    pool: Option<Pool>,
    restored: Notify,
}

impl Backups {
    /// An engine whose database works.
    #[must_use]
    pub fn ready(pool: Pool, database: PathBuf, folder: PathBuf) -> Self {
        Self {
            folder,
            database,
            pool: Some(pool),
            restored: Notify::new(),
        }
    }

    /// An engine whose database cannot be used: only the files can be worked with.
    #[must_use]
    pub fn damaged(database: PathBuf, folder: PathBuf) -> Self {
        Self {
            folder,
            database,
            pool: None,
            restored: Notify::new(),
        }
    }

    /// Returns when a copy was put in the place of the damaged database.
    pub async fn restored(&self) {
        self.restored.notified().await;
    }

    fn store(&self) -> Result<&Pool, Problem> {
        self.pool.as_ref().ok_or_else(not_ready)
    }

    /// The time of the newest copy, as the damaged engine tells it.
    fn newest(&self) -> Option<String> {
        let all = xd_store_kit::list(&self.folder).ok()?;
        all.first().map(|saved| rfc3339(saved.created_at))
    }

    /// The list that is there is copied first, then the copy takes its place.
    async fn put_back(&self, saved: &Saved) -> Result<(), Problem> {
        let file = saved.path(&self.folder);
        match &self.pool {
            Some(pool) => {
                // Copies are not removed now: the one to restore must stay until it is read.
                xd_store_kit::copy(pool, &self.folder, usize::MAX, false).await?;
                xd_store_kit::restore(pool, &file).await?;
            }
            None => {
                xd_store_kit::restore_file(&self.database, &file)?;
                self.restored.notify_one();
            }
        }
        Ok(())
    }
}

/// The store cannot be used yet.
fn not_ready() -> Problem {
    Problem::new(StatusCode::SERVICE_UNAVAILABLE, "engine.not_ready").with("part", "store")
}

fn missing() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "backup.missing")
}

/// One copy as clients see it.
#[derive(Serialize, ToSchema)]
pub struct Backup {
    id: String,
    created_at: String,
    bytes: u64,
    automatic: bool,
}

fn shown(saved: Saved) -> Backup {
    Backup {
        created_at: rfc3339(saved.created_at),
        id: saved.id,
        bytes: saved.bytes,
        automatic: saved.automatic,
    }
}

/// What a restoration reports; it is done when the answer is written.
#[derive(Serialize, ToSchema)]
pub struct Operation {
    id: String,
    state: &'static str,
    total: u32,
    results: Vec<Done>,
    #[schema(value_type = String)]
    undo_until: Option<String>,
}

/// The result for one copy.
#[derive(Serialize, ToSchema)]
pub struct Done {
    id: String,
    ok: bool,
    #[schema(value_type = ProblemBody)]
    problem: Option<()>,
}

fn operation(id: String) -> Operation {
    Operation {
        id: format!("op_{}", &crate::new_key()[..26]),
        state: "done",
        total: 1,
        results: vec![Done {
            id,
            ok: true,
            problem: None,
        }],
        undo_until: None,
    }
}

/// The copies of the download list, the newest first.
#[utoipa::path(
    get,
    path = "/backups",
    responses((status = 200, description = "Done", body = Vec<Backup>)),
)]
pub(super) async fn list(
    Extension(backups): Extension<Arc<Backups>>,
) -> Result<Json<Vec<Backup>>, Problem> {
    let all = xd_store_kit::list(&backups.folder)?;
    Ok(Json(all.into_iter().map(shown).collect()))
}

/// Makes a copy now.
#[utoipa::path(
    post,
    path = "/backups",
    responses(
        (status = 201, description = "Created", body = Backup),
        (status = 507, description = "disk.full", body = ProblemBody),
    ),
)]
pub(super) async fn create(
    Extension(backups): Extension<Arc<Backups>>,
) -> Result<(StatusCode, Json<Backup>), Problem> {
    let pool = backups.store()?;
    let made = xd_store_kit::copy(pool, &backups.folder, KEEP, false).await?;
    Ok((StatusCode::CREATED, Json(shown(made))))
}

/// Brings a copy back. The present list is copied first.
#[utoipa::path(
    post,
    path = "/backups/{id}/restorations",
    params(("id" = String, Path)),
    responses(
        (status = 202, description = "Accepted, still running", body = Operation),
        (status = 404, description = "backup.missing", body = ProblemBody),
    ),
)]
pub(super) async fn restore(
    Extension(backups): Extension<Arc<Backups>>,
    Path(id): Path<String>,
) -> Result<(StatusCode, Json<Operation>), Problem> {
    let saved = xd_store_kit::find(&backups.folder, &id)?.ok_or_else(missing)?;
    backups.put_back(&saved).await?;
    Ok((StatusCode::ACCEPTED, Json(operation(saved.id))))
}

/// Without a key. A damaged store says its part and the time of the newest copy. An engine that
/// works answers with `status::routes` instead.
#[utoipa::path(
    get,
    path = "/health",
    responses((status = 503, description = "engine.not_ready {part}", body = ProblemBody)),
)]
pub(super) async fn health(Extension(backups): Extension<Arc<Backups>>) -> Problem {
    let problem = not_ready();
    match backups.newest() {
        Some(at) => problem.with("backup_at", at),
        None => problem,
    }
}

fn copy_router<S: Clone + Send + Sync + 'static>(backups: &Arc<Backups>) -> OpenApiRouter<S> {
    OpenApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(restore))
        .layer(Extension(backups.clone()))
}

fn health_router<S: Clone + Send + Sync + 'static>(backups: &Arc<Backups>) -> OpenApiRouter<S> {
    OpenApiRouter::new()
        .routes(routes!(health))
        .layer(Extension(backups.clone()))
}

/// The routes of the module `backups`, without the `/api/v1` prefix.
#[must_use]
pub fn routes(backups: &Arc<Backups>) -> Routes {
    Routes {
        module: "backups",
        router: copy_router::<ApiState>(backups),
    }
}

async fn nothing_else() -> Problem {
    not_ready()
}

/// What a damaged engine serves: `/health` and `/backups`, and `engine.not_ready` for the rest.
pub fn damaged_router(backups: &Arc<Backups>) -> Router {
    let (inner, _) = copy_router(backups)
        .merge(health_router(backups))
        .split_for_parts();
    Router::new()
        .nest(PREFIX, inner)
        .fallback(any(nothing_else))
}
