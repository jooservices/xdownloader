//! The routes of the Downloads API: probe a link, add it, read, change and remove it, and the folders
//! a user may use. They command the core through [`xd_core::control::Downloads`] and find sources
//! and lanes in the registry of the modules.
//!
//! Not wired yet, and what stands in for it: see the pull request of XDWL-120.
mod convert;
mod downloads;
mod filter;
mod probes;
mod problem;
mod support;
mod time;
mod wire;

use std::path::Path;
use std::sync::Arc;

use axum::Extension;
use tokio::sync::RwLock;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::Routes;
use xd_core::files::Files;
use xd_core::module::Registry;

pub use probes::Draft;
pub use problem::ApiError;
pub use wire::ProbeAnswer;

use support::{DRAFT_LIFE, Kept, Once};

/// The user of every download until users exist.
const OWNER: &str = "local";
/// Who adds a download through the API.
const BY: &str = "user";
/// The allowed folder every client may use; an empty `Target::root` means this one.
const DEFAULT_ROOT: &str = "downloads";

/// What the routes share: where to find sources and lanes, the disk, and what is remembered for a while.
pub struct App {
    registry: Arc<RwLock<Registry>>,
    files: Arc<dyn Files>,
    folder: String,
    once: Once,
    drafts: Kept<Draft>,
}

impl App {
    /// `folder` is the download folder of the system, shown to clients with `/` between the parts.
    #[must_use]
    pub fn new(registry: Arc<RwLock<Registry>>, files: Arc<dyn Files>, folder: &Path) -> Self {
        Self {
            registry,
            files,
            folder: crate::show(folder),
            once: Once::default(),
            drafts: Kept::new(DRAFT_LIFE),
        }
    }

    /// What a probe found out, kept for ten minutes under its `draft`.
    #[must_use]
    pub fn draft(&self, id: &str) -> Option<Draft> {
        self.drafts.get(id)
    }
}

/// The routes of the module `downloads`, without the `/api/v1` prefix.
#[must_use]
pub fn routes(app: Arc<App>) -> Routes {
    let router = OpenApiRouter::new()
        .routes(routes!(probes::probe))
        .routes(routes!(downloads::list, downloads::add))
        .routes(routes!(
            downloads::get,
            downloads::change,
            downloads::remove
        ))
        .routes(routes!(downloads::roots))
        .layer(Extension(app));
    Routes {
        module: "downloads",
        router,
    }
}
