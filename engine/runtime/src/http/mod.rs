//! The routes of the Downloads API: probe a link, add it, read, change and remove it, and the folders
//! a user may use. They command the core through [`xd_core::control::Downloads`] and find sources
//! and lanes in the registry of the modules.
//!
//! Not wired yet, and what stands in for it: see the pull request of XDWL-120.
//!
//! In front of every route stands the guard of the local key ([`protect`]): only programs that know
//! the key of this computer, and the own Web UI, may call the engine.
mod assets;
mod backups;
mod batch;
mod capture;
mod categories;
mod content;
mod convert;
mod cookies;
mod credentials;
mod downloads;
mod filter;
mod groups;
mod insight;
mod listen;
mod local;
mod local_auth;
mod modules;
mod notifications;
mod openings;
mod operations;
mod people;
mod probes;
mod problem;
mod queues;
mod start_code;
mod status;
mod summary;
mod support;
mod tags;
mod time;
mod transfers;
mod wire;
mod zip_files;

use std::path::Path;
use std::sync::Arc;

use axum::Extension;
use axum::middleware::from_fn;
use tokio::sync::RwLock;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use xd_api_kit::{ApiState, ProgressHub, Routes};
use xd_core::files::Files;
use xd_core::module::Registry;
use xd_core::supervisor::Supervisor;
use xd_feature_capture::app::resolve::Resolutions;
use xd_platform_os::Os;

use crate::store::SqliteDownloads;

pub use assets::{assets, complete};
pub use backups::{Backups, KEEP, damaged_router, routes as backup_routes};
pub use capture::looker as capture_looker;
pub use capture::mount as capture;
pub use capture::mount_ruled as capture_ruled;
pub use capture::mount_with as capture_with;
pub use capture::resolutions;
pub use capture::rules as capture_rules;
pub use capture::shared as capture_shared;
pub use categories::mount as categories;
pub use content::available;
pub(crate) use convert::{RequestPatch, request_patch, set_stop_queue_after, stop_queue_after_of};
pub use credentials::{mount as credentials, routes as credentials_routes};
pub use groups::mount as groups;
pub use insight::mount as insight;
pub use listen::Listen;
pub(crate) use listen::bind;
pub use local_auth::{Access, LocalKey, guard, protect, write_key};
pub use modules::{Modules, routes as modules};
pub use notifications::{Channel, Channels};
pub use operations::{Action, Keep, Operation, OperationInput, OperationTarget, run};
pub use people::mount as people;
pub use probes::Draft;
pub use queues::{Queue, QueueInput, QueueOrder};
pub use status::{Status, routes as status_routes};
pub use summary::{Counts, Summary, summary, try_summary};
pub use tags::mount as tags;
pub use wire::ProbeAnswer;
pub use zip_files::mount as zip_files;

use support::{DRAFT_LIFE, IMPORT_LIFE, Kept};

/// The prefix of every route.
pub(crate) const PREFIX: &str = "/api/v1";

/// The user of every download until users exist.
const OWNER: &str = "local";
/// Who adds a download through the API.
const BY: &str = "user";
/// The allowed folder every client may use; an empty `Target::root` means this one.
pub(crate) const DEFAULT_ROOT: &str = "downloads";

/// What the routes of the summary, the content and the openings need of the engine.
pub struct Desk {
    /// The downloads and their resume marks.
    pub store: Arc<SqliteDownloads>,
    /// The speed of every download that runs.
    pub hub: Arc<ProgressHub>,
    /// Opens files and folders on this computer.
    pub os: Arc<dyn Os>,
}

/// What the routes share: where to find sources and lanes, the disk, and the drafts of the probes.
pub struct App {
    registry: Arc<RwLock<Registry>>,
    files: Arc<dyn Files>,
    folder: String,
    desk: Desk,
    supervisor: Option<Arc<Supervisor>>,
    drafts: Kept<Draft>,
    channels: Channels,
    undo: Kept<operations::Undone>,
    resolutions: Option<Arc<Resolutions>>,
    tidy: Option<Arc<xd_feature_library::Tidy>>,
    clock: crate::Clock,
    /// The files of the ZIPs that were read, by download and size.
    listings: Kept<Arc<Vec<xd_feature_library::domain::zip_index::ZipEntry>>>,
    /// The downloads of the imports that were read and not yet added.
    imports: Kept<Arc<Vec<xd_core::control::New>>>,
}

impl App {
    /// `folder` is the download folder of the system, shown to clients with `/` between the parts.
    #[must_use]
    pub fn new(
        registry: Arc<RwLock<Registry>>,
        files: Arc<dyn Files>,
        folder: &Path,
        desk: Desk,
    ) -> Self {
        Self {
            registry,
            files,
            folder: crate::show(folder),
            desk,
            supervisor: None,
            drafts: Kept::new(DRAFT_LIFE),
            channels: Channels::default(),
            undo: Kept::new(operations::UNDO_LIFE),
            resolutions: None,
            tidy: None,
            clock: Arc::new(crate::commands::now_ms),
            listings: Kept::new(DRAFT_LIFE),
            imports: Kept::new(IMPORT_LIFE),
        }
    }

    /// Connects the page resolutions: a link added with the id of one gets its page and headers.
    #[must_use]
    pub fn with_resolutions(mut self, resolutions: Arc<Resolutions>) -> Self {
        self.resolutions = Some(resolutions);
        self
    }

    /// Connects the check of the finished files; a list that is read starts it when it is due.
    #[must_use]
    pub fn with_tidy(mut self, tidy: Arc<xd_feature_library::Tidy>) -> Self {
        self.tidy = Some(tidy);
        self
    }

    /// Uses `clock` (Unix milliseconds) when starting a tidy check.
    #[must_use]
    pub fn with_clock(mut self, clock: crate::Clock) -> Self {
        self.clock = clock;
        self
    }

    /// Starts the check of the finished files in the background when it is due.
    fn tidy_if_due(&self, downloads: &Arc<dyn xd_core::control::Downloads>) {
        if let Some(tidy) = &self.tidy {
            crate::tidy::kick(tidy, downloads, &self.desk.store, (self.clock)());
        }
    }

    /// Gives `link` (a download added from a resolution) the page and the headers of the
    /// resolution; what the client sent itself stays.
    fn adopt_resolution(&self, link: &mut wire::NewDownload) {
        let Some(url) = link.url.as_deref() else {
            return;
        };
        let context = link
            .resolution
            .as_deref()
            .and_then(|id| self.resolutions.as_ref()?.context(id));
        let Some(context) = context else {
            return;
        };
        if link.page_url.is_none() {
            link.page_url.clone_from(&context.page_url);
        }
        let mut headers = link.headers.take().unwrap_or_default();
        for (name, value) in context.headers_for(url) {
            if !headers
                .iter()
                .any(|own| own.name.eq_ignore_ascii_case(&name))
            {
                headers.push(wire::Header { name, value });
            }
        }
        link.headers = Some(headers);
    }

    /// Connects the supervisor so probe requests can ask it for duplicate links.
    #[must_use]
    pub fn with_supervisor(mut self, supervisor: Arc<Supervisor>) -> Self {
        self.supervisor = Some(supervisor);
        self
    }

    /// The channels to the phone that are set up; the others answer `channel.off`.
    #[must_use]
    pub fn with_channels(mut self, channels: Channels) -> Self {
        self.channels = channels;
        self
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
        .routes(routes!(notifications::test))
        .merge(file_routes())
        .merge(operation_routes())
        .merge(queue_routes())
        .merge(transfer_routes())
        .layer(from_fn(local::mark))
        .layer(Extension(app));
    Routes {
        module: "downloads",
        router,
    }
}

/// The routes of the summary and of the files on the disk.
fn file_routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(summary::read))
        .routes(routes!(content::read))
        .routes(routes!(openings::open))
}

/// The routes of the bulk operations.
fn operation_routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(operations::start))
        .routes(routes!(operations::read))
        .routes(routes!(operations::reverse))
}

/// The routes that write the list to a file and read it back.
fn transfer_routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(transfers::export))
        .routes(routes!(transfers::preview))
        .routes(routes!(transfers::apply))
}

/// The routes of the queues and of their order.
fn queue_routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(queues::list, queues::create))
        .routes(routes!(queues::change, queues::remove))
        .routes(routes!(queues::order))
}
