//! `/storage/roots`: add and take away a folder that downloads may use.
//!
//! The list (`GET`) belongs to the runtime; [`Storage::roots`] gives it the rows.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path as FsPath, PathBuf};
use std::sync::Arc;

use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{Actor, ApiState, Problem, Role, Routes, may};
use xd_platform_files::{DiskFiles, space};
use xd_store_kit::{Pool, StoreError};

use crate::app::folders::{in_use, refusal};
use crate::roots;

/// The folder that is there from the start; it cannot be taken away.
const DEFAULT: &str = "downloads";

/// Put into a request by the part that knows the request came from the computer of the engine
/// itself. A request without it is refused with `access.not_local` where it changes folders.
#[derive(Clone, Copy, Debug)]
pub struct Local;

/// A folder the user may use.
#[derive(Serialize, ToSchema)]
pub struct Root {
    pub id: String,
    pub path: String,
    pub free_bytes: u64,
    pub total_bytes: u64,
    pub writable: bool,
    pub default: bool,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
}

/// The allowed folders of the engine.
pub struct Storage {
    files: Arc<DiskFiles>,
}

impl Storage {
    /// `files` holds the folders; the folders that were added before come back with [`load`](Self::load).
    #[must_use]
    pub fn new(files: Arc<DiskFiles>) -> Self {
        Self { files }
    }

    /// Allows again the folders that were added before the engine stopped.
    ///
    /// # Errors
    /// The error of the store.
    pub async fn load(&self, pool: &Pool) -> Result<(), StoreError> {
        for (id, path) in roots::all(pool).await? {
            self.files.add_root(&id, PathBuf::from(path));
        }
        Ok(())
    }

    /// Every allowed folder with its free and total bytes.
    #[must_use]
    pub fn roots(&self) -> Vec<Root> {
        self.files
            .roots()
            .into_iter()
            .map(|(id, path)| root(id, &path))
            .collect()
    }
}

fn root(id: String, path: &FsPath) -> Root {
    let space = space(path);
    let (free_bytes, total_bytes) = space.as_ref().copied().unwrap_or((0, 0));
    Root {
        default: id == DEFAULT,
        id,
        path: path.to_string_lossy().replace('\\', "/"),
        free_bytes,
        total_bytes,
        writable: space.is_ok(),
    }
}

/// A new id: `r_` and 8 hexadecimal digits from the random keys of the system.
fn new_id() -> String {
    let part = RandomState::new().build_hasher().finish();
    format!("r_{:08x}", part & 0xffff_ffff)
}

fn not_local() -> Problem {
    Problem::new(StatusCode::FORBIDDEN, "access.not_local")
}

/// Only an admin at the computer itself.
fn allow(actor: &Actor, local: Option<Extension<Local>>) -> Result<(), Problem> {
    may(actor, Role::Admin, None)?;
    local.map(|_| ()).ok_or_else(not_local)
}

/// Allows a folder.
#[utoipa::path(
    post,
    path = "/storage/roots",
    request_body = Input,
    responses(
        (status = 201, description = "Created", body = Root),
        (status = 403, description = "access.not_local, access.denied", body = Problem),
        (status = 422, description = "folder.not_allowed {reason}", body = Problem),
    ),
)]
pub(super) async fn add(
    State(api): State<ApiState>,
    Extension(storage): Extension<Arc<Storage>>,
    actor: Actor,
    local: Option<Extension<Local>>,
    body: Bytes,
) -> Result<(StatusCode, Json<Root>), Problem> {
    allow(&actor, local)?;
    let input: Input = serde_json::from_slice(&body).map_err(|_| refused("body"))?;
    let known: Vec<PathBuf> = storage.files.roots().into_iter().map(|(_, p)| p).collect();
    let path = PathBuf::from(&input.path);
    if let Some(reason) = refusal(&path, &known) {
        return Err(refused(reason));
    }
    let id = new_id();
    roots::insert(&api.pool, &id, &input.path).await?;
    storage.files.add_root(&id, path.clone());
    Ok((StatusCode::CREATED, Json(root(id, &path))))
}

fn refused(reason: &str) -> Problem {
    Problem::new(StatusCode::UNPROCESSABLE_ENTITY, "folder.not_allowed").with("reason", reason)
}

/// Takes a folder away. The files in it stay.
#[utoipa::path(
    delete,
    path = "/storage/roots/{id}",
    params(("id" = String, Path)),
    responses(
        (status = 204, description = "Done"),
        (status = 403, description = "access.not_local, access.denied", body = Problem),
        (status = 409, description = "folder.in_use", body = Problem),
    ),
)]
pub(super) async fn remove(
    State(api): State<ApiState>,
    Extension(storage): Extension<Arc<Storage>>,
    actor: Actor,
    local: Option<Extension<Local>>,
    Path(id): Path<String>,
) -> Result<StatusCode, Problem> {
    allow(&actor, local)?;
    if id == DEFAULT || in_use(api.downloads.as_ref(), &id).await {
        return Err(Problem::new(StatusCode::CONFLICT, "folder.in_use"));
    }
    roots::delete(&api.pool, &id).await?;
    storage.files.remove_root(&id);
    Ok(StatusCode::NO_CONTENT)
}

/// The routes of `/storage/roots` that change the folders, without the `/api/v1` prefix.
#[must_use]
pub fn storage_routes(storage: Arc<Storage>) -> Routes {
    let router = OpenApiRouter::new()
        .routes(routes!(add))
        .routes(routes!(remove))
        .layer(Extension(storage));
    Routes {
        module: crate::MODULE,
        router,
    }
}
