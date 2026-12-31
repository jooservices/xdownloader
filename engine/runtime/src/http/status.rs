//! `GET /health` and `GET /capabilities`: what the engine can do and whether it is ready.
//!
//! Health looks at the database file and at the disk of the home folder. Capabilities are what the
//! modules that run say about themselves; a module that is off or failed adds nothing.
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::http::StatusCode;
use axum::{Extension, Json};
use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use tokio::sync::RwLock;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{Problem, Routes};
use xd_core::module::Registry;
use xd_feature_access::Accounts;

use super::time::rfc3339;
use super::wire::{ProblemBody, any_value};

const DATABASE: &str = "engine.db";
const BACKUPS: &str = "backups";
/// The user of every request until users exist.
const USER: &str = "local";

/// What the routes of this file share.
pub struct Status {
    registry: Arc<RwLock<Registry>>,
    home: PathBuf,
    accounts: Option<Arc<Accounts>>,
}

impl Status {
    /// `home` is the home folder of the engine: `engine.db` and `backups/` are in it.
    #[must_use]
    pub fn new(registry: Arc<RwLock<Registry>>, home: &Path) -> Self {
        Self {
            registry,
            home: home.to_path_buf(),
            accounts: None,
        }
    }

    /// Connects the accounts store so `GET /capabilities` reports `setup.needed` while no user exists.
    #[must_use]
    pub fn with_accounts(mut self, accounts: Option<Arc<Accounts>>) -> Self {
        self.accounts = accounts;
        self
    }

    async fn needs_setup(&self) -> bool {
        match &self.accounts {
            Some(accounts) => accounts.needs_setup().await.unwrap_or(false),
            None => false,
        }
    }

    /// The home folder takes a new file: a full or missing disk does not.
    async fn disk_works(&self) -> bool {
        let probe = self.home.join(format!("engine-{}.probe", crate::new_key()));
        let written = tokio::fs::write(&probe, b"").await.is_ok();
        let removed = tokio::fs::remove_file(&probe).await.is_ok();
        written && removed
    }

    /// Can the database file be opened and read?
    fn store_works(&self) -> bool {
        readable(&self.home.join(DATABASE))
    }

    /// When the newest backup was made, as RFC 3339.
    fn backup_at(&self) -> Option<String> {
        newest(&self.home.join(BACKUPS)).map(rfc3339)
    }
}

fn readable(path: &Path) -> bool {
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    Connection::open_with_flags(path, flags)
        .and_then(|db| {
            db.query_row("SELECT count(*) FROM sqlite_master", [], |row| {
                row.get::<_, i64>(0)
            })
        })
        .is_ok()
}

/// The change time of the newest file of the folder, in milliseconds since 1970.
fn newest(directory: &Path) -> Option<i64> {
    // A `Result` is a list of one or none: what cannot be read is left out.
    std::fs::read_dir(directory)
        .ok()?
        .flatten()
        .flat_map(|entry| entry.metadata())
        .flat_map(|meta| meta.modified())
        .flat_map(|time| time.duration_since(std::time::UNIX_EPOCH))
        .flat_map(|age| i64::try_from(age.as_millis()))
        .max()
}

fn not_ready(part: &str) -> Problem {
    Problem::new(StatusCode::SERVICE_UNAVAILABLE, "engine.not_ready").with("part", part)
}

/// The engine is up.
#[derive(Serialize, ToSchema)]
pub struct Health {
    #[schema(schema_with = any_value)]
    status: &'static str,
    version: &'static str,
}

/// The name and the role of the user who asks.
#[derive(Serialize, ToSchema)]
pub struct Who {
    name: &'static str,
    role: &'static str,
}

/// What this engine can do; a client hides what is not listed.
#[derive(Serialize, ToSchema)]
pub struct Capabilities {
    version: &'static str,
    #[schema(schema_with = any_value)]
    api: &'static str,
    modules: Vec<String>,
    capabilities: Vec<String>,
    conflicts: Vec<String>,
    local: bool,
    user: Who,
}

/// Tells whether the engine can work. `part` is `store` or `disk`; a damaged store adds `backup_at`.
#[utoipa::path(
    get,
    path = "/health",
    responses(
        (status = 200, description = "Done", body = Health),
        (status = 503, description = "engine.not_ready {part}", body = ProblemBody),
    ),
    security(()),
)]
pub(super) async fn health(
    Extension(status): Extension<Arc<Status>>,
) -> Result<Json<Health>, Problem> {
    if !status.disk_works().await {
        return Err(not_ready("disk"));
    }
    if !status.store_works() {
        let problem = not_ready("store");
        return Err(match status.backup_at() {
            Some(at) => problem.with("backup_at", at),
            None => problem,
        });
    }
    Ok(Json(Health {
        status: "ready",
        version: env!("CARGO_PKG_VERSION"),
    }))
}

/// The ids and the capabilities of the modules that run. The engine serves the computer it runs on
/// only, so `local` is true.
#[utoipa::path(
    get,
    path = "/capabilities",
    responses(
        (status = 200, description = "Done", body = Capabilities),
        (status = 401, description = "access.no_key", body = ProblemBody),
        (status = 403, description = "access.denied", body = ProblemBody),
    ),
)]
pub(super) async fn capabilities(Extension(status): Extension<Arc<Status>>) -> Json<Capabilities> {
    let registry = status.registry.read().await;
    let mut modules = Vec::new();
    let mut names = BTreeSet::new();
    for manifest in registry.manifests() {
        modules.push(manifest.id.to_owned());
        names.extend(manifest.capabilities.iter().map(|name| (*name).to_owned()));
    }
    drop(registry);
    if status.needs_setup().await {
        names.insert("setup.needed".to_owned());
    }
    Json(Capabilities {
        version: env!("CARGO_PKG_VERSION"),
        api: "v1",
        modules,
        capabilities: names.into_iter().collect(),
        conflicts: Vec::new(),
        local: true,
        user: Who {
            name: USER,
            role: "admin",
        },
    })
}

/// The routes of the module `status`, without the `/api/v1` prefix.
#[must_use]
pub fn routes(status: Arc<Status>) -> Routes {
    let router = OpenApiRouter::new()
        .routes(routes!(health))
        .routes(routes!(capabilities))
        .layer(Extension(status));
    Routes {
        module: "status",
        router,
    }
}
