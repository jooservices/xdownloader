//! Assembly of the engine: the only place that names the modules.
mod checksum;
mod commands;
mod daily;
mod damaged;
mod diary;
mod direct;
pub mod grabber;
mod home;
pub mod http;
mod library;
mod lock;
mod log;
pub mod modules;
mod placed;
mod range_read;
pub mod recover;
mod schedule;
mod secrets;
pub mod settings;
pub mod store;
pub mod tidy;
mod transfer;
#[cfg(test)]
mod unready;
mod web;

use std::collections::BTreeMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::{RwLock, broadcast, watch};
use xd_api_kit::ApiState;
pub use xd_core::control::Stop;
use xd_core::control::{Downloads, Events, Secrets};
use xd_core::files::Files;
use xd_core::module::{Context, Module, Registry};
use xd_core::supervisor::Supervisor;
use xd_feature_library::Categories;
use xd_platform_files::DiskFiles;
use xd_platform_os::{Clipboard, Os};
use xd_store_kit::StoreError;

pub use home::{Env, Host, download_dir, home_dir, show};
pub use lock::{LockFile, acquire};
pub use log::{Log, scrub};
pub use secrets::KEY_FILE_VARIABLE;
pub use settings::Settings;

/// The last port that is tried.
pub const LAST_PORT: u16 = 17489;

/// Source of Unix time in milliseconds, injectable for deterministic tests.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;

/// How the engine starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The home folder.
    pub home: PathBuf,
    /// The first port to try; the next free one up to 17489 is used.
    pub port: u16,
    /// Open the Web UI in the browser when the engine is up.
    pub open_browser: bool,
    /// The output of `npm run build` of the Web UI, served at `/`; none: the engine has no page.
    pub web_dir: Option<PathBuf>,
    /// An address named by the owner instead of `127.0.0.1` and the next free port.
    pub listen: Option<http::Listen>,
    /// The public keys (minisign) that may sign the site rules, as the text of a `.pub` file or its second line.
    pub rule_keys: Vec<String>,
}

/// Why the engine did not start.
#[derive(Debug)]
pub enum StartError {
    /// Another engine holds the lock; `port` is 0 while it has not written `engine.json`.
    AlreadyRunning {
        /// The port of the other engine.
        port: u16,
    },
    /// No port from the first one to 17489 is free.
    PortTaken,
    /// The database cannot be used.
    Store(StoreError),
    /// The key of the computer cannot be read or made.
    Key(io::Error),
    /// The download folder cannot be made.
    Folder(io::Error),
    /// The address of the owner cannot be opened.
    Listen(io::Error),
    /// The address of the owner can be reached by other devices, and the owner did not allow it.
    NotLocal(SocketAddr),
    /// The folder of the Web UI holds no `index.html`.
    WebDir(PathBuf),
}

impl StartError {
    /// The exit code of the program: 3 already running, 4 `store.newer`, 1 everything else.
    #[must_use]
    pub const fn exit_code(&self) -> u8 {
        match self {
            Self::AlreadyRunning { .. } => 3,
            Self::Store(StoreError::Newer { .. }) => 4,
            _ => 1,
        }
    }
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRunning { port: 0 } => write!(f, "xDownloader is already running"),
            Self::AlreadyRunning { port } => {
                write!(f, "xDownloader is already running on port {port}")
            }
            Self::PortTaken => write!(f, "no port from 17480 to {LAST_PORT} is free"),
            Self::Store(e) => write!(f, "the database cannot be used: {e}"),
            Self::Key(e) => write!(f, "the key of the computer cannot be used: {e}"),
            Self::Folder(e) => write!(f, "the download folder cannot be made: {e}"),
            Self::Listen(e) => write!(f, "the address cannot be opened: {e}"),
            Self::NotLocal(address) => write!(
                f,
                "{address} can be reached by other devices; add --allow-remote to allow it"
            ),
            Self::WebDir(dir) => write!(f, "{} holds no index.html", show(dir)),
        }
    }
}

impl std::error::Error for StartError {}

/// `engine.json` in the home folder: written after the port is open, removed on a clean stop.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineFile {
    /// The port on 127.0.0.1.
    pub port: u16,
    /// The process id.
    pub pid: u32,
    /// The version of the engine.
    pub version: String,
}

impl EngineFile {
    const NAME: &'static str = "engine.json";

    /// Reads it; `None` when it is missing or damaged.
    #[must_use]
    pub fn read(home: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(home.join(Self::NAME)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn new(port: u16) -> Self {
        Self {
            port,
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    fn write(&self, home: &Path) -> io::Result<()> {
        let text = serde_json::to_string(self).unwrap_or_default();
        std::fs::write(home.join(Self::NAME), text)
    }

    fn remove(home: &Path) {
        let _ = std::fs::remove_file(home.join(Self::NAME));
    }
}

/// The address of the Web UI of an engine.
#[must_use]
pub fn address(port: u16) -> String {
    format!("http://127.0.0.1:{port}/")
}

/// Opens the Web UI with the program of the system.
///
/// # Errors
/// The code of the failure of the system, for example `os.unsupported`.
pub fn open_browser(os: &dyn Os, port: u16) -> Result<(), String> {
    open_address(os, &address(port))
}

/// Opens the Web UI at a new start address of this engine. The browser has no key; the code in the
/// address buys it the cookie of a session.
fn open_start(os: &dyn Os, access: &http::Access) -> Result<(), String> {
    open_address(os, &access.start_address())
}

fn open_address(os: &dyn Os, address: &str) -> Result<(), String> {
    os.open(Path::new(address)).map_err(|f| f.code)
}

/// The adapter of the computer this program runs on.
#[must_use]
pub fn system_os() -> Box<dyn Os> {
    xd_platform_os::system()
}

/// Checks that an engine could start in `home`, without starting one: takes the lock, makes the
/// key and opens the database. Everything is released when it returns.
///
/// # Errors
/// The reason [`run`] would give, see [`StartError`]; `AlreadyRunning` when an engine runs.
pub fn preflight(home: &Path) -> Result<(), StartError> {
    let _lock = acquire(home)?;
    http::write_key(home).map_err(StartError::Key)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(StartError::Key)?;
    runtime.block_on(async {
        let pool = xd_store_kit::open(&home.join("engine.db"))
            .await
            .map_err(StartError::Store)?;
        xd_store_kit::prepare(&pool)
            .await
            .map_err(StartError::Store)
    })
}

/// The modules of the engine; a new module is one line here. The library module is added by
/// [`serve`]: it needs the pool, the disk and the events.
fn modules() -> Vec<Arc<dyn Module>> {
    vec![
        Arc::new(direct::DirectModule),
        Arc::new(web::HttpModule),
        Arc::new(grabber::GrabberModule),
    ]
}

// 32 bytes from the keys that the system gives every `RandomState` when the process starts.
fn new_key() -> String {
    (0..4)
        .map(|n| {
            let mut hash = RandomState::new().build_hasher();
            hash.write_u8(n);
            format!("{:016x}", hash.finish())
        })
        .collect()
}

fn context(
    events: &Events,
    downloads: Arc<dyn Downloads>,
    files: Arc<dyn Files>,
    secrets: Arc<dyn Secrets>,
) -> (Context, watch::Sender<serde_json::Value>) {
    let (settings_tx, settings) = watch::channel(serde_json::Value::Null);
    let cx = Context {
        events: events.clone(),
        downloads,
        secrets,
        files,
        settings,
    };
    (cx, settings_tx)
}

/// A context for the tests of the modules, which command no download and use no disk.
#[cfg(test)]
fn test_context(events: &Events) -> (Context, watch::Sender<serde_json::Value>) {
    let downloads = Arc::new(unready::stubs::NoDownloads);
    let files = Arc::new(unready::stubs::NoFiles);
    let secrets = Arc::new(xd_platform_secrets::MemoryVault::new());
    context(events, downloads, files, secrets)
}

/// The disk the engine may write to: the download folder, made when it is missing.
fn disk(folder: &Path) -> Result<Arc<DiskFiles>, StartError> {
    std::fs::create_dir_all(folder).map_err(StartError::Folder)?;
    let roots = BTreeMap::from([(http::DEFAULT_ROOT.to_owned(), folder.to_path_buf())]);
    Ok(Arc::new(DiskFiles::new(roots)))
}

/// What the core gives to the assembly: the modules, what they are lent, the desk, the scheduler
/// of the downloads, the switch of the modules and the supervisor.
struct Core {
    registry: Arc<RwLock<Registry>>,
    cx: Context,
    desk: http::Desk,
    turns: schedule::Scheduler,
    switch: Arc<modules::Modules>,
    supervisor: Arc<Supervisor>,
}

/// The modules that run, the settings store that records a folder when a download is added, the
/// disk the engine may write to, and the clock used for completion times.
struct Prepared {
    modules: Vec<Arc<dyn Module>>,
    settings: Arc<Settings>,
    files: Arc<DiskFiles>,
    clock: Clock,
}

/// The core: the store, the disk, the supervisor of the downloads and the modules. Downloads that
/// were stored go on.
async fn core(
    prepared: Prepared,
    pool: xd_store_kit::Pool,
    events: &Events,
    secrets: Arc<dyn Secrets>,
    os: Arc<dyn Os>,
    hub: Arc<xd_api_kit::ProgressHub>,
    log: Arc<Log>,
) -> Result<Core, StartError> {
    let Prepared {
        modules: all,
        settings,
        files,
        clock,
    } = prepared;
    let opened = store::SqliteDownloads::open(pool.clone()).await;
    let store = Arc::new(opened.map_err(StartError::Store)?);
    // A move that was killed in the middle of a copy leaves a temporary file: it is not a download.
    let _ = xd_feature_library::sweep_moves(&files);
    // The modules need the downloads to start, the downloads need the modules to find a source:
    // the registry is made empty first and filled when the modules have started.
    let registry = Arc::new(RwLock::new(Registry::default()));
    let disk: Arc<dyn Files> = files.clone();
    let work = Arc::new(
        transfer::Transfer::new(registry.clone(), disk.clone(), hub.clone())
            .with_log(log)
            .with_host_limits(Arc::new(store::SqliteHostLimits::new(pool.clone()))),
    );
    let commands = Arc::new(
        commands::Commands::with_clock(store.clone(), work, events.clone(), clock)
            .with_settings(settings)
            .with_placement(registry.clone(), files.clone()),
    );
    let (cx, _settings) = context(events, commands.clone(), disk.clone(), secrets);
    *registry.write().await = Registry::start(all.clone(), cx.clone()).await;
    let switch = modules::Modules::started(registry.clone(), all, cx.clone()).await;
    let adopted = commands.adopt_stored(&*disk).await;
    adopted.map_err(StartError::Store)?;
    let desk = desk(&pool, store, os, hub).await?;
    let turns = commands.scheduler();
    let supervisor = commands.supervisor();
    Ok(Core {
        registry,
        cx,
        desk,
        turns,
        switch,
        supervisor,
    })
}

/// The routes of every part of the API, put under `/api/v1`.
fn api(
    app: Arc<http::App>,
    modules: http::Modules,
    backups: &Arc<http::Backups>,
    extra: Vec<xd_api_kit::Routes>,
    state: ApiState,
) -> axum::Router {
    let mut all = vec![
        http::routes(app),
        http::modules(Arc::new(modules)),
        http::backup_routes(backups),
        xd_feature_library::preferences_routes(),
    ];
    all.extend(extra);
    xd_api_kit::assemble(all, state).0
}

/// What the routes of the summary, the files and the openings use; the tables of the library are
/// made first.
async fn desk(
    pool: &xd_store_kit::Pool,
    store: Arc<store::SqliteDownloads>,
    os: Arc<dyn Os>,
    hub: Arc<xd_api_kit::ProgressHub>,
) -> Result<http::Desk, StartError> {
    xd_feature_library::prepare(pool)
        .await
        .map_err(StartError::Store)?;
    Ok(http::Desk { store, hub, os })
}

/// Runs the engine until `stop` fires: lock, database, modules, port, `engine.json`; on stop the
/// workers end, the marks are saved and `engine.json` is removed.
///
/// # Errors
/// Why it could not start; see [`StartError`].
pub async fn run(options: Options, stop: Stop) -> Result<(), StartError> {
    let computer = Computer {
        os: Arc::from(system_os()),
        folder: download_dir(Host::current(), &|name| std::env::var(name).ok()),
    };
    serve(options, stop, modules(), computer).await
}

/// What the engine finds on the computer it runs on.
pub struct Computer {
    /// Opens addresses and shows files.
    pub os: Arc<dyn Os>,
    /// The download folder: the only place the engine saves into; it is made when it is missing.
    pub folder: PathBuf,
}

/// [`run`] on this computer, with these modules.
///
/// # Errors
/// Why it could not start; see [`StartError`].
pub async fn serve(
    options: Options,
    stop: Stop,
    all: Vec<Arc<dyn Module>>,
    computer: Computer,
) -> Result<(), StartError> {
    let clipboard: Arc<dyn Clipboard> = Arc::from(xd_platform_os::clipboard::system());
    serve_with_clipboard(options, stop, all, computer, clipboard).await
}

/// [`serve`] with a caller-provided clipboard adapter (used by tests to inject a fake clipboard).
///
/// # Errors
/// Why it could not start; see [`StartError`].
pub async fn serve_with_clipboard(
    options: Options,
    stop: Stop,
    all: Vec<Arc<dyn Module>>,
    computer: Computer,
    clipboard: Arc<dyn Clipboard>,
) -> Result<(), StartError> {
    serve_with_clock(
        options,
        stop,
        all,
        computer,
        clipboard,
        Arc::new(commands::now_ms),
    )
    .await
}

/// Injectable dependencies for [`serve_inner`].
struct RuntimeParts {
    clipboard: Arc<dyn Clipboard>,
    clock: Clock,
    secrets: Arc<dyn Secrets>,
}

/// [`serve`] with a caller-provided secret store (used by tests to inject `KeyFileVault`).
///
/// # Errors
/// Why it could not start; see [`StartError`].
pub async fn serve_with_secrets(
    options: Options,
    stop: Stop,
    all: Vec<Arc<dyn Module>>,
    computer: Computer,
    secrets: Arc<dyn Secrets>,
) -> Result<(), StartError> {
    let parts = RuntimeParts {
        clipboard: Arc::from(xd_platform_os::clipboard::system()),
        clock: Arc::new(commands::now_ms),
        secrets,
    };
    serve_inner(options, stop, all, computer, parts).await
}

/// [`serve`] with a caller-provided clipboard adapter and clock (used by tests for deterministic time).
///
/// # Errors
/// Why it could not start; see [`StartError`].
pub async fn serve_with_clock(
    options: Options,
    stop: Stop,
    all: Vec<Arc<dyn Module>>,
    computer: Computer,
    clipboard: Arc<dyn Clipboard>,
    clock: Clock,
) -> Result<(), StartError> {
    let secrets = secrets::build(
        secrets::secrets_choice(&|name| std::env::var(name).ok()),
        &options.home,
    );
    let parts = RuntimeParts {
        clipboard,
        clock,
        secrets,
    };
    serve_inner(options, stop, all, computer, parts).await
}

async fn serve_inner(
    options: Options,
    mut stop: Stop,
    mut all: Vec<Arc<dyn Module>>,
    computer: Computer,
    parts: RuntimeParts,
) -> Result<(), StartError> {
    let RuntimeParts {
        clipboard,
        clock,
        secrets,
    } = parts;
    let Computer { os, folder } = computer;
    if let Some(dir) = options.web_dir.as_ref().filter(|dir| !http::complete(dir)) {
        return Err(StartError::WebDir(dir.clone()));
    }
    let _lock = acquire(&options.home)?;
    EngineFile::remove(&options.home);
    let (log, key) = open_log_and_key(&options.home)?;
    let Some(pool) =
        damaged::store(&options.home, options.port, options.listen, &log, &stop).await?
    else {
        return Ok(());
    };
    let events = Events(broadcast::channel(256).0);
    let files = disk(&folder)?;
    all.push(Arc::new(library::LibraryModule::new(Arc::new(
        Categories::new(
            pool.clone(),
            files.clone(),
            events.clone(),
            Arc::new(library::SystemClock),
        ),
    ))));
    checksum::register(&mut all);
    let manifests: Vec<_> = all.iter().map(|m| m.manifest()).collect();
    let ids: Vec<_> = manifests.iter().map(|m| m.id).collect();
    let opened = Settings::open(pool.clone(), secrets.clone(), &manifests).await;
    let settings = Arc::new(opened.map_err(StartError::Store)?);
    let library_settings = settings.watch(xd_feature_library::MODULE);
    let wired: Vec<_> = all.into_iter().map(|m| settings.wire(m)).collect();
    let hub = Arc::new(xd_api_kit::ProgressHub::new());
    let Core {
        registry,
        cx,
        desk,
        turns,
        switch,
        supervisor,
    } = core(
        Prepared {
            modules: wired,
            settings: settings.clone(),
            files: files.clone(),
            clock: clock.clone(),
        },
        pool.clone(),
        &events,
        secrets.clone(),
        os.clone(),
        hub.clone(),
        log.clone(),
    )
    .await?;
    let (challenges, resolutions, book, rules) =
        capture_parts(&pool, &registry, &options.rule_keys, &clock, &log, &stop).await;
    let tidy = Arc::new(xd_feature_library::Tidy::new(
        pool.clone(),
        files.clone(),
        library_settings.clone(),
    ));
    tidy::kick(&tidy, &cx.downloads, &desk.store, clock());
    let app = Arc::new(
        download_app(
            &registry,
            cx.files.clone(),
            &folder,
            desk,
            supervisor.clone(),
            resolutions.clone(),
            tidy,
        )
        .with_clock(clock),
    );
    let runner = checksum::after_runner(
        pool.clone(),
        registry.clone(),
        cx.downloads.clone(),
        secrets,
        events.clone(),
        library_settings,
        folder,
    )
    .await;
    let modules = http::Modules::new(registry.clone(), manifests, settings).switching(switch);
    let (backups, daily) = backups_and_daily(&pool, &options.home, &log);
    let features = feature_routes(
        &pool,
        &registry,
        &cx,
        &ids,
        files,
        (resolutions, book.clone()),
        app.clone(),
    )
    .await?;
    let copies = tokio::spawn(daily.run(stop.clone()));
    let after = tokio::spawn(runner.listen(stop.clone()));
    // Subscribe and reconcile waiting captures before starting the scheduler so no early failure
    // is missed and restored captures advance automatically after a restart.
    let fallbacks = tokio::spawn(xd_feature_capture::app::fallback::watch(
        pool.clone(),
        cx.downloads.clone(),
        events.clone(),
        stop.clone(),
        challenges,
    ));
    let clipboard = tokio::spawn(xd_feature_capture::app::clipboard::watch_with(
        pool.clone(),
        clipboard,
        events.clone(),
        stop.clone(),
        book,
    ));
    let starts = tokio::spawn(turns.run(stop.clone()));
    let (live, feed) = live_feed(&pool, &stop, hub);
    let state = ApiState {
        downloads: cx.downloads,
        pool,
        events,
    };
    let (listener, port, access, people) = open_port(key, &options, &state.pool).await?;
    let status = Arc::new(
        http::Status::new(registry.clone(), &options.home).with_accounts(access.accounts()),
    );
    let mut extra = vec![
        xd_feature_library::saved_filter_routes(),
        http::status_routes(status),
        live,
        people,
    ];
    extra.extend(features);
    let router = api(app, modules, &backups, extra, state);
    let router = http::protect(router, access.clone());
    let router = with_web(router, options.web_dir.as_deref());
    let engine = EngineFile {
        port,
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    engine.write(&options.home).map_err(StartError::Key)?;
    log.write("info", "engine started", &[("port", &port.to_string())]);
    maybe_open_browser(options.open_browser, &log, &*os, &access);
    let service = router.into_make_service_with_connect_info::<SocketAddr>();
    let served = axum::serve(listener, service).with_graceful_shutdown(async move {
        stop.wait().await;
    });
    // Serving ends only on the stop signal: the accept loop of axum never returns an error.
    let _ = served.await;
    let _ = tokio::join!(copies, feed, starts, fallbacks, clipboard, rules, after);
    wind_down(&supervisor, &registry, &ids).await;
    EngineFile::remove(&options.home);
    log.write("info", "engine stopped", &[]);
    Ok(())
}

/// The copies of the database: the routes that make and restore them, and the daily copy.
fn backups_and_daily(
    pool: &xd_store_kit::Pool,
    home: &Path,
    log: &Arc<Log>,
) -> (Arc<http::Backups>, daily::Daily) {
    let folder = damaged::folder(home);
    let backups = Arc::new(http::Backups::ready(
        pool.clone(),
        home.join("engine.db"),
        folder.clone(),
    ));
    let daily = daily::Daily {
        pool: pool.clone(),
        folder,
        log: log.clone(),
        clock: Arc::new(daily::system_clock),
    };
    (backups, daily)
}

/// Opens the log of the engine and writes the key of the local API.
fn open_log_and_key(home: &Path) -> Result<(Arc<Log>, http::LocalKey), StartError> {
    let log = Log::open(&home.join("logs")).map_err(StartError::Key)?;
    let key = http::write_key(home).map_err(StartError::Key)?;
    Ok((Arc::new(log), key))
}

/// What the engine shares between the parts of capture: the looker of human checks, the page resolutions, the
/// book of signed site rules and the task of its daily check.
async fn capture_parts(
    pool: &xd_store_kit::Pool,
    registry: &RwLock<Registry>,
    keys: &[String],
    clock: &Clock,
    log: &Arc<Log>,
    stop: &Stop,
) -> (
    Arc<dyn xd_feature_capture::app::challenge::Challenges>,
    Arc<xd_feature_capture::app::resolve::Resolutions>,
    Arc<xd_feature_capture::app::rules::RuleBook>,
    tokio::task::JoinHandle<()>,
) {
    let (challenges, resolutions) = http::capture_shared(registry).await;
    let (book, task) = site_rules(pool, registry, keys, clock, log, stop).await;
    (challenges, resolutions, book, task)
}

/// The signed site rules: the book that the decisions read and the task of the daily check. When the store
/// cannot give the rules, the book is empty and nothing is checked; the same store error stops the start
/// where the routes are made.
async fn site_rules(
    pool: &xd_store_kit::Pool,
    registry: &RwLock<Registry>,
    keys: &[String],
    clock: &Clock,
    log: &Arc<Log>,
    stop: &Stop,
) -> (
    Arc<xd_feature_capture::app::rules::RuleBook>,
    tokio::task::JoinHandle<()>,
) {
    match http::capture_rules(pool, registry, keys, clock.clone()).await {
        Ok((book, updater)) => {
            let log = log.clone();
            let run = updater.run(stop.clone(), move |outcome| note_rules(&log, outcome));
            (book, tokio::spawn(run))
        }
        Err(error) => {
            log.write("warn", "site rules unavailable", &[("code", error.code())]);
            let empty = Arc::new(xd_feature_capture::app::rules::RuleBook::empty());
            (empty, tokio::spawn(async {}))
        }
    }
}

/// Writes the result of one check of the site rules to the log: the code or the sequence, never the file.
fn note_rules(log: &Log, outcome: &xd_feature_capture::app::rules::Outcome) {
    use xd_feature_capture::app::rules::Outcome;
    match outcome {
        Outcome::Idle => {}
        Outcome::Current => log.write("info", "site rules current", &[]),
        Outcome::Loaded { sequence } => {
            log.write(
                "info",
                "site rules loaded",
                &[("sequence", &sequence.to_string())],
            );
        }
        Outcome::Refused { code } => log.write("warn", "site rules refused", &[("code", code)]),
    }
}

/// What runs of the downloads ends first, with what it stores, and then the modules stop.
async fn wind_down(
    supervisor: &xd_core::supervisor::Supervisor,
    registry: &RwLock<Registry>,
    ids: &[&str],
) {
    supervisor.close().await;
    stop_modules(registry, ids).await;
}

async fn stop_modules(registry: &RwLock<Registry>, ids: &[&str]) {
    let mut registry = registry.write().await;
    for id in ids {
        registry.stop(id).await;
    }
}

/// The shared state of the routes of the downloads, with the page resolutions it reads.
fn download_app(
    registry: &Arc<RwLock<Registry>>,
    files: Arc<dyn xd_core::files::Files>,
    folder: &Path,
    desk: http::Desk,
    supervisor: Arc<xd_core::supervisor::Supervisor>,
    resolutions: Arc<xd_feature_capture::app::resolve::Resolutions>,
    tidy: Arc<xd_feature_library::Tidy>,
) -> http::App {
    http::App::new(registry.clone(), files, folder, desk)
        .with_supervisor(supervisor)
        .with_resolutions(resolutions)
        .with_tidy(tidy)
}

/// Prepares the feature tables and returns the guarded routes of the mounted features.
async fn feature_routes(
    pool: &xd_store_kit::Pool,
    registry: &RwLock<Registry>,
    cx: &Context,
    ids: &[&str],
    files: Arc<DiskFiles>,
    capture: (
        Arc<xd_feature_capture::app::resolve::Resolutions>,
        Arc<xd_feature_capture::app::rules::RuleBook>,
    ),
    app: Arc<http::App>,
) -> Result<Vec<xd_api_kit::Routes>, StartError> {
    let mut routes = http::insight(
        pool,
        cx.downloads.clone(),
        ids.iter().map(|id| (*id).to_owned()).collect(),
    )
    .await
    .map_err(StartError::Store)?;
    routes.extend(
        http::capture_ruled(pool, registry, capture.0, capture.1)
            .await
            .map_err(StartError::Store)?,
    );
    routes.extend(
        http::credentials(pool, cx.secrets.clone())
            .await
            .map_err(StartError::Store)?,
    );
    routes.extend(http::categories(files));
    routes.extend(http::tags());
    routes.extend(http::groups());
    routes.extend(http::zip_files(app));
    Ok(routes)
}

/// `GET /events`, and the task that follows the stored events for it until `stop` ends.
fn live_feed(
    pool: &xd_store_kit::Pool,
    stop: &Stop,
    hub: Arc<xd_api_kit::ProgressHub>,
) -> (xd_api_kit::Routes, tokio::task::JoinHandle<()>) {
    let live = xd_api_kit::Live::new(hub);
    let routes = live.routes();
    let (pool, stop) = (pool.clone(), stop.clone());
    (
        routes,
        tokio::spawn(async move { live.run(pool, stop).await }),
    )
}

/// The port, the guard that stands in front of it, and the routes of the people who sign in; the
/// guard learns their accounts.
async fn open_port(
    key: http::LocalKey,
    options: &Options,
    pool: &xd_store_kit::Pool,
) -> Result<(TcpListener, u16, Arc<http::Access>, xd_api_kit::Routes), StartError> {
    let (listener, port) = http::bind(options.port, options.listen).await?;
    let access = access_for(key, port, options.listen);
    let people = http::people(&access, pool)
        .await
        .map_err(StartError::Store)?;
    Ok((listener, port, access, people))
}

/// The guard of the engine. On an address that the owner opened to other devices it accepts any
/// host name, and still needs the key.
fn access_for(key: http::LocalKey, port: u16, listen: Option<http::Listen>) -> Arc<http::Access> {
    let access = http::Access::new(key, port);
    let opened = listen.is_some_and(|listen| listen.opens_to_others());
    Arc::new(if opened {
        access.open_to_others()
    } else {
        access
    })
}

/// The routes, and the Web UI at `/` when the owner named its folder.
fn with_web(router: axum::Router, web_dir: Option<&Path>) -> axum::Router {
    match web_dir {
        Some(dir) => router.merge(http::assets(dir)),
        None => router,
    }
}

fn maybe_open_browser(open: bool, log: &Log, os: &dyn Os, access: &http::Access) {
    if open {
        report(log, open_start(os, access));
    }
}

fn report(log: &Log, result: Result<(), String>) {
    if let Err(code) = result {
        log.write("warn", "browser not opened", &[("code", &code)]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU8, Ordering};
    use xd_platform_os::Call;
    use xd_platform_os::fake::FakeOs;

    #[test]
    fn exit_codes() {
        let newer = StoreError::Newer {
            found: 3,
            supported: 2,
        };
        assert_eq!(StartError::AlreadyRunning { port: 1 }.exit_code(), 3);
        assert_eq!(StartError::Store(newer).exit_code(), 4);
        assert_eq!(StartError::Store(StoreError::Busy).exit_code(), 1);
        assert_eq!(StartError::PortTaken.exit_code(), 1);
        assert_eq!(StartError::Key(io::Error::other("x")).exit_code(), 1);
        assert_eq!(StartError::Folder(io::Error::other("x")).exit_code(), 1);
    }

    #[test]
    fn messages_are_clear() {
        let all = [
            (StartError::AlreadyRunning { port: 0 }, "already running"),
            (StartError::AlreadyRunning { port: 17481 }, "port 17481"),
            (StartError::PortTaken, "17489"),
            (StartError::Store(StoreError::Busy), "store.busy"),
            (StartError::Key(io::Error::other("boom")), "boom"),
            (StartError::Folder(io::Error::other("bang")), "bang"),
        ];
        for (error, part) in all {
            assert!(error.to_string().contains(part), "{error}");
        }
    }

    #[test]
    fn the_browser_gets_the_address() {
        let os = FakeOs::default();
        open_browser(&os, 17481).unwrap();
        let calls = os.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![Call::Open(PathBuf::from("http://127.0.0.1:17481/"))]
        );
        os.refuse.store(true, std::sync::atomic::Ordering::SeqCst);
        assert!(open_browser(&os, 1).is_err());
    }

    #[test]
    fn preflight_passes_on_a_good_home_and_refuses_a_running_engine() {
        let dir = tempfile::tempdir().unwrap();
        preflight(dir.path()).unwrap();
        assert!(dir.path().join("engine.db").is_file());
        preflight(dir.path()).unwrap();
        let held = acquire(dir.path()).unwrap();
        assert!(matches!(
            preflight(dir.path()),
            Err(StartError::AlreadyRunning { port: 0 })
        ));
        drop(held);
    }

    #[test]
    fn preflight_names_a_damaged_database() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("engine.db"), "only text, no database").unwrap();
        let error = preflight(dir.path()).unwrap_err();
        assert!(matches!(&error, StartError::Store(e) if e.code() == "store.damaged"));
    }

    #[test]
    fn preflight_reports_a_key_that_cannot_be_made() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("engine.key")).unwrap();
        assert!(matches!(preflight(dir.path()), Err(StartError::Key(_))));
    }

    #[test]
    fn a_new_key_is_long_and_different_every_time() {
        let (a, b) = (new_key(), new_key());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }

    #[test]
    fn the_engine_file_survives_a_round_trip_and_damage() {
        let dir = tempfile::tempdir().unwrap();
        assert!(EngineFile::read(dir.path()).is_none());
        let file = EngineFile {
            port: 17480,
            pid: 7,
            version: "1".into(),
        };
        file.write(dir.path()).unwrap();
        assert_eq!(EngineFile::read(dir.path()), Some(file));
        std::fs::write(dir.path().join("engine.json"), "{").unwrap();
        assert!(EngineFile::read(dir.path()).is_none());
    }

    #[test]
    fn a_failed_browser_is_logged_and_a_good_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let log = Log::open(dir.path()).unwrap();
        report(&log, Ok(()));
        report(&log, Err("os.unsupported".into()));
        let text = std::fs::read_to_string(dir.path().join("engine.log")).unwrap();
        assert_eq!(text.lines().count(), 1);
        assert!(text.contains("os.unsupported"));
    }

    struct Probe(&'static AtomicU8);

    #[async_trait::async_trait]
    impl Module for Probe {
        fn manifest(&self) -> xd_core::module::Manifest {
            xd_core::module::Manifest {
                id: "probe",
                requires: &[],
                capabilities: &[],
                settings_schema: "{}",
            }
        }
        async fn start(
            &self,
            _cx: Context,
        ) -> Result<xd_core::module::Contributions, xd_core::module::ModuleError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Ok(xd_core::module::Contributions::default())
        }
        async fn stop(&self) {
            self.0.fetch_add(10, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn modules_start_with_the_engine_and_stop_with_it() {
        static STEPS: AtomicU8 = AtomicU8::new(0);
        let dir = tempfile::tempdir().unwrap();
        let (tx, rx) = watch::channel(false);
        let options = Options {
            rule_keys: Vec::new(),
            home: dir.path().to_path_buf(),
            port: 0,
            open_browser: false,
            web_dir: None,
            listen: Some(http::Listen {
                address: SocketAddr::from(([127, 0, 0, 1], 0)),
                allow_remote: false,
            }),
        };
        let all: Vec<Arc<dyn Module>> = vec![Arc::new(Probe(&STEPS))];
        let computer = Computer {
            os: Arc::new(FakeOs::default()),
            folder: dir.path().join("downloads"),
        };
        let engine = tokio::spawn(serve(options, Stop(rx), all, computer));
        while EngineFile::read(dir.path()).is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(STEPS.load(Ordering::SeqCst), 1);
        tx.send(true).unwrap();
        engine.await.unwrap().unwrap();
        assert_eq!(STEPS.load(Ordering::SeqCst), 11);
    }

    /// One request on its own connection, with these header lines; the socket to read the answer from.
    async fn ask(port: u16, path: &str, headers: &[&str]) -> tokio::net::TcpStream {
        use tokio::io::AsyncWriteExt;
        let lines = ["Host: 127.0.0.1", "Connection: close"]
            .iter()
            .chain(headers);
        let head = lines.map(|line| format!("{line}\r\n")).collect::<String>();
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let request = format!("GET {path} HTTP/1.1\r\n{head}\r\n");
        socket.write_all(request.as_bytes()).await.unwrap();
        socket
    }

    /// The whole answer as text.
    async fn fetch(port: u16, path: &str, headers: &[&str]) -> String {
        use tokio::io::AsyncReadExt;
        let mut text = String::new();
        ask(port, path, headers)
            .await
            .read_to_string(&mut text)
            .await
            .unwrap();
        text
    }

    /// The answer up to the end of its head, for a stream that never ends.
    async fn head(port: u16, path: &str, headers: &[&str]) -> String {
        use tokio::io::AsyncReadExt;
        let mut socket = ask(port, path, headers).await;
        let mut text = Vec::new();
        while !text.ends_with(b"\r\n\r\n") {
            text.push(socket.read_u8().await.unwrap());
        }
        String::from_utf8(text).unwrap()
    }

    /// An engine on a free port, started as a user starts it, with a fake computer that records
    /// what is opened.
    struct Running {
        dir: tempfile::TempDir,
        port: u16,
        os: Arc<FakeOs>,
        stop: watch::Sender<bool>,
        engine: tokio::task::JoinHandle<Result<(), StartError>>,
    }

    impl Running {
        async fn start(open_browser: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let os = Arc::new(FakeOs::default());
            let (stop, rx) = watch::channel(false);
            let options = Options {
                rule_keys: Vec::new(),
                home: dir.path().to_path_buf(),
                port: 0,
                open_browser,
                web_dir: None,
                listen: Some(http::Listen {
                    address: SocketAddr::from(([127, 0, 0, 1], 0)),
                    allow_remote: false,
                }),
            };
            let computer = Computer {
                os: os.clone(),
                folder: dir.path().join("downloads"),
            };
            let mut engine = tokio::spawn(serve(options, Stop(rx), vec![], computer));
            let port = loop {
                if let Some(file) = EngineFile::read(dir.path())
                    && file.port > 0
                {
                    break file.port;
                }
                tokio::select! {
                    result = &mut engine => panic!("the engine ended before readiness: {result:?}"),
                    () = tokio::time::sleep(std::time::Duration::from_millis(10)) => {}
                }
            };
            Self {
                dir,
                port,
                os,
                stop,
                engine,
            }
        }

        async fn end(self) {
            self.stop.send(true).unwrap();
            self.engine.await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn the_browser_gets_a_start_address_that_works_once_and_buys_the_cookie() {
        let running = Running::start(true).await;
        let port = running.port;
        let opened = opened(&running.os);
        assert_eq!(opened.len(), 1, "{opened:?}");
        let own = format!("http://127.0.0.1:{port}");
        let start = opened[0].strip_prefix(&own).unwrap();
        assert!(start.starts_with("/start?code="), "{start}");
        let first = fetch(port, start, &[]).await;
        assert!(first.starts_with("HTTP/1.1 303"), "{first}");
        let cookie = first.lines().find_map(|l| l.strip_prefix("set-cookie: "));
        let cookie = cookie.unwrap().split(';').next().unwrap().to_owned();
        let again = fetch(port, start, &[]).await;
        assert!(again.starts_with("HTTP/1.1 401"), "{again}");
        assert!(again.contains("session.refused"), "{again}");
        let roots = "/api/v1/storage/roots";
        let without = fetch(port, roots, &[]).await;
        assert!(without.starts_with("HTTP/1.1 401"), "{without}");
        assert!(without.contains("access.no_key"), "{without}");
        let with = fetch(port, roots, &[&format!("Cookie: {cookie}")]).await;
        assert!(with.starts_with("HTTP/1.1 200"), "{with}");
        let key = std::fs::read_to_string(running.dir.path().join("engine.key")).unwrap();
        let with = fetch(port, roots, &[&format!("Authorization: Bearer {key}")]).await;
        assert!(with.starts_with("HTTP/1.1 200"), "{with}");
        running.end().await;
    }

    /// One request with a body on its own connection; the whole answer as text.
    async fn send(port: u16, method: &str, path: &str, key: &str, body: &str) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let head = format!(
            "Host: 127.0.0.1\r\nConnection: close\r\nAuthorization: Bearer {key}\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
        let mut socket = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let request = format!("{method} {path} HTTP/1.1\r\n{head}\r\n{body}");
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut text = String::new();
        socket.read_to_string(&mut text).await.unwrap();
        text
    }

    #[tokio::test]
    async fn the_summary_the_preferences_and_the_openings_work_on_the_running_engine() {
        let running = Running::start(false).await;
        let key = std::fs::read_to_string(running.dir.path().join("engine.key")).unwrap();
        let port = running.port;
        let summary = send(port, "GET", "/api/v1/summary", &key, "").await;
        assert!(summary.starts_with("HTTP/1.1 200"), "{summary}");
        assert!(summary.contains("\"bytes_per_sec\":0"), "{summary}");
        let change = r#"{"theme":"dark"}"#;
        let patched = send(port, "PATCH", "/api/v1/me/preferences", &key, change).await;
        assert!(patched.starts_with("HTTP/1.1 200"), "{patched}");
        let read = send(port, "GET", "/api/v1/me/preferences", &key, "").await;
        assert!(read.contains("\"theme\":\"dark\""), "{read}");
        // The request comes from this computer, so it is not refused as `access.not_local`.
        let open = r#"{"what":"file"}"#;
        let url = "/api/v1/downloads/dl_none/openings";
        let opened = send(port, "POST", url, &key, open).await;
        assert!(opened.starts_with("HTTP/1.1 404"), "{opened}");
        assert!(opened.contains("download.missing"), "{opened}");
        running.end().await;
    }

    #[tokio::test]
    async fn the_tables_of_the_downloads_exist_when_the_engine_is_up() {
        let running = Running::start(false).await;
        let db = rusqlite::Connection::open(running.dir.path().join("engine.db")).unwrap();
        let tables = ["core_download", "core_mark", "kit_event"];
        for table in tables {
            let sql = format!("SELECT COUNT(*) FROM {table}");
            assert_eq!(db.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        }
        running.end().await;
    }

    #[tokio::test]
    async fn the_event_stream_is_open_for_the_page() {
        let running = Running::start(false).await;
        let key = std::fs::read_to_string(running.dir.path().join("engine.key")).unwrap();
        let auth = format!("Authorization: Bearer {key}");
        let stream = head(running.port, "/api/v1/events", &[&auth]).await;
        assert!(stream.starts_with("HTTP/1.1 200"), "{stream}");
        assert!(
            stream.contains("content-type: text/event-stream"),
            "{stream}"
        );
        running.end().await;
    }

    #[tokio::test]
    async fn without_a_browser_no_start_code_is_made() {
        let running = Running::start(false).await;
        assert!(opened(&running.os).is_empty());
        running.end().await;
    }

    #[tokio::test]
    async fn engine_starts_with_key_file_vault_when_key_file_is_missing() {
        const CHILD: &str = "XD_TEST_MISSING_KEY_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let running = Running::start(false).await;
            let health = fetch(running.port, "/api/v1/health", &[]).await;
            assert!(health.starts_with("HTTP/1.1 200"), "{health}");
            running.end().await;
            return;
        }
        let keys = tempfile::tempdir().unwrap();
        let missing = keys.path().join("absent").join("secrets.key");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::engine_starts_with_key_file_vault_when_key_file_is_missing",
            ])
            .env(CHILD, "1")
            .env(KEY_FILE_VARIABLE, &missing)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(!missing.exists());
    }

    /// What the fake computer was asked to open, in order.
    fn opened(os: &FakeOs) -> Vec<String> {
        let calls = os.calls.lock().unwrap().clone();
        let paths = calls.into_iter().map(|call| match call {
            Call::Open(path) => Some(path),
            _ => None,
        });
        paths
            .flatten()
            .map(|path| path.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn only_what_was_opened_is_listed() {
        let os = FakeOs::default();
        os.open(Path::new("one")).unwrap();
        os.show_in_folder(Path::new("two")).unwrap();
        os.open(Path::new("three")).unwrap();
        assert_eq!(opened(&os), ["one", "three"]);
    }

    #[tokio::test]
    async fn feature_routes_stops_when_a_feature_schema_is_newer() {
        let dir = tempfile::tempdir().unwrap();
        let pool = xd_store_kit::open(&dir.path().join("engine.db"))
            .await
            .unwrap();
        xd_store_kit::prepare(&pool).await.unwrap();
        pool.write(|tx| {
            tx.execute(
                "INSERT INTO kit_migration(module, version, applied_at) VALUES ('insight', 99, 1)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        let (cx, _settings) = test_context(&Events(broadcast::channel(1).0));
        let files = disk(&dir.path().join("downloads")).unwrap();
        let registry = RwLock::new(Registry::default());
        let resolutions = http::resolutions(&registry).await;
        let store = Arc::new(store::SqliteDownloads::open(pool.clone()).await.unwrap());
        let desk = http::Desk {
            store,
            hub: Arc::new(xd_api_kit::ProgressHub::new()),
            os: Arc::new(FakeOs::default()),
        };
        let app = Arc::new(http::App::new(
            Arc::new(RwLock::new(Registry::default())),
            files.clone(),
            dir.path(),
            desk,
        ));
        let err = feature_routes(
            &pool,
            &registry,
            &cx,
            &[],
            files,
            (
                resolutions,
                Arc::new(xd_feature_capture::app::rules::RuleBook::empty()),
            ),
            app,
        )
        .await
        .err()
        .expect("newer insight schema");
        assert!(matches!(err, StartError::Store(StoreError::Newer { .. })));

        let home = tempfile::tempdir().unwrap();
        let db = xd_store_kit::open(&home.path().join("engine.db"))
            .await
            .unwrap();
        xd_store_kit::prepare(&db).await.unwrap();
        db.write(|tx| {
            tx.execute(
                "INSERT INTO kit_migration(module, version, applied_at) VALUES ('capture', 99, 1)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        drop(db);
        let (_stop, rx) = watch::channel(false);
        let options = Options {
            rule_keys: Vec::new(),
            home: home.path().to_path_buf(),
            port: 0,
            open_browser: false,
            web_dir: None,
            listen: Some(http::Listen {
                address: SocketAddr::from(([127, 0, 0, 1], 0)),
                allow_remote: false,
            }),
        };
        let computer = Computer {
            os: Arc::new(FakeOs::default()),
            folder: home.path().join("downloads"),
        };
        let err = serve(options, Stop(rx), vec![], computer)
            .await
            .expect_err("newer capture schema");
        assert!(matches!(err, StartError::Store(StoreError::Newer { .. })));
    }
}
