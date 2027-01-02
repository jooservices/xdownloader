//! The transfer side of the core: probes a link with the source that fits, loads planned ranges
//! through a configurable worker pool, writes them through the files of the platform, and says what
//! is safe.
mod layout;
mod meter;
mod piece;

use std::collections::HashMap;
use std::sync::{Arc, Mutex as Lock, PoisonError};

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock, mpsc};
use tokio::time::Instant;
use xd_api_kit::ProgressHub;
use xd_core::control::{Failure, Snapshot, Stop};
use xd_core::files::{FileHandle, Files, OnExisting, Place, Removal};
use xd_core::hosts::{HostLimits, HostLimitsMemory};
use xd_core::lane::Lane;
use xd_core::module::{Choice, Registry};
use xd_core::resume::{Mark, SavedPiece, Validator};
use xd_core::source::{Probe, Source, Transfer as How};
use xd_core::supervisor::{Report, Work};
use xd_core::transition::Signal;
use xd_core::worker::{ConnectionPool, PoolConfig, PoolEnd, PoolJob};
use xd_core::writer::Writer;

use layout::{Layout, decide, split};
use meter::Meter;
use piece::failure_of;

/// The end of the name of a file that is not complete.
const PARTIAL: &str = ".dang-tai";

#[derive(Debug, PartialEq, Eq)]
enum Ended {
    Done,
    Stopped,
}

/// A file that is being written, and what the mark needs to know about it.
struct Live {
    writer: Arc<Mutex<Writer>>,
    size: u64,
    validator: Option<Validator>,
    modified: Option<i64>,
}

type Shared = Arc<Mutex<Live>>;

/// Does the work of the downloads for the supervisor.
pub(crate) struct Transfer {
    registry: Arc<RwLock<Registry>>,
    files: Arc<dyn Files>,
    hub: Arc<ProgressHub>,
    log: Option<Arc<crate::Log>>,
    pool_config: PoolConfig,
    host_limits: Arc<dyn HostLimits>,
    live: Lock<HashMap<String, Shared>>,
}

impl Transfer {
    pub(crate) fn new(
        registry: Arc<RwLock<Registry>>,
        files: Arc<dyn Files>,
        hub: Arc<ProgressHub>,
    ) -> Self {
        Self {
            registry,
            files,
            hub,
            log: None,
            pool_config: runtime_pool_config(),
            host_limits: Arc::new(HostLimitsMemory::default()),
            live: Lock::default(),
        }
    }

    pub(crate) fn with_host_limits(mut self, limits: Arc<dyn HostLimits>) -> Self {
        self.host_limits = limits;
        self
    }

    pub(crate) fn with_log(mut self, log: Arc<crate::Log>) -> Self {
        self.log = Some(log);
        self
    }

    fn lives(&self) -> std::sync::MutexGuard<'_, HashMap<String, Shared>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The unfinished file: new when nothing usable is on the disk, else opened. Returns the file
    /// and the parts that are still to load.
    async fn open(
        &self,
        place: &Place,
        size: u64,
        layout: Layout,
    ) -> Result<(Box<dyn FileHandle>, Vec<SavedPiece>), Failure> {
        if !layout.fresh
            && let Ok(handle) = self.files.open(place).await
        {
            return Ok((handle, layout.pieces));
        }
        // A file that cannot be continued is made again; it may be missing, so a failure is no news.
        let _ = self.files.remove(place, Removal::Delete).await;
        let handle = self.files.create(place, Some(size)).await?;
        Ok((handle, split(size)))
    }

    async fn attempt(
        &self,
        d: &Snapshot,
        (probe, mark): (Probe, Option<Mark>),
        stop: Stop,
        report: &Report,
    ) -> Result<Ended, Failure> {
        let (source, lane) = choose(&self.registry, d).await?;
        if !matches!(source.transfer(), How::Ranged(_)) {
            return Err(Failure::new("source.unsupported"));
        }
        let resumable = probe.resumable;
        let item = probe
            .items
            .into_iter()
            .next()
            .ok_or_else(|| Failure::new("source.missing"))?;
        let size = item
            .size
            .ok_or_else(|| Failure::new("source.size_unknown"))?;
        if size > 0
            && !resumable
            && let Some(log) = &self.log
        {
            log.write("warn", "source.no_ranges", &[]);
        }
        let layout = decide(mark.as_ref(), &item, size, resumable)?;
        let (handle, pieces) = self.open(&partial_place(d), size, layout).await?;
        let writer = Arc::new(Mutex::new(Writer::new(
            handle,
            report.attempt(),
            pieces.clone(),
        )));
        let live = Arc::new(Mutex::new(Live {
            writer: writer.clone(),
            size,
            validator: item.validator.clone(),
            modified: item.modified,
        }));
        self.lives().insert(d.id.clone(), live.clone());
        let initial_done = pieces.iter().map(|piece| piece.done).sum();
        let (mut meter, first) = Meter::start(&d.id, Some(size), initial_done, Instant::now());
        self.hub.put(first);
        let (progress, mut progress_rx) = mpsc::channel(128);
        let hub = Arc::clone(&self.hub);
        let meter_task = tokio::spawn(async move {
            while let Some(bytes) = progress_rx.recv().await {
                if let Some(update) = meter.note(bytes, Instant::now()) {
                    hub.put(update);
                }
            }
        });
        let result = ConnectionPool::new(self.pool_config)
            .run(
                PoolJob {
                    source,
                    request: d.request.clone(),
                    item,
                    lane,
                    writer,
                    pieces,
                    resumable,
                    progress: Some(progress),
                    host: host_key(d.request.site()),
                    host_limits: Some(Arc::clone(&self.host_limits)),
                    user_rule: None,
                },
                report,
                stop,
            )
            .await;
        let _ = meter_task.await;
        let result = result.map_err(failure_of)?;
        Ok(match result.end {
            PoolEnd::Complete => Ended::Done,
            PoolEnd::Stopped => Ended::Stopped,
        })
    }
}

fn host_key(site: &str) -> Option<String> {
    let uri = http::Uri::try_from(site).ok()?;
    uri.scheme_str()?;
    uri.host().map(str::to_ascii_lowercase)
}

#[cfg(test)]
mod host_key_tests {
    use super::host_key;

    #[test]
    fn host_keys_keep_the_authority_and_ignore_links_without_a_scheme() {
        assert_eq!(host_key("https://A.com:8443"), Some("a.com".into()));
        assert_eq!(host_key("a.com"), None);
        assert_eq!(host_key("https://"), None);
    }
}

fn runtime_pool_config() -> PoolConfig {
    let config = PoolConfig::default();
    let range_request_size = config.range_request_size
        - config.range_request_size / u64::from(config.default_connections);
    PoolConfig {
        range_request_size,
        race_policy: xd_core::planner::RacePolicy {
            minimum_time_remaining: std::time::Duration::MAX,
            free_time_factor: u64::MAX,
        },
        ..config
    }
}

/// The source for the link and the first lane that may be used.
pub(crate) async fn choose(
    registry: &RwLock<Registry>,
    d: &Snapshot,
) -> Result<(Arc<dyn Source>, Arc<dyn Lane>), Failure> {
    let registry = registry.read().await;
    let source = registry.source(&d.request).map_err(unsuitable)?.clone();
    let lanes = registry.lanes(d).await;
    let lane = lanes.first().ok_or_else(|| Failure::new("lane.none"))?;
    Ok((source, Arc::clone(lane)))
}

/// Why no source can be chosen.
fn unsuitable(choice: Choice) -> Failure {
    match choice {
        Choice::Nothing => Failure::new("source.unsupported"),
        Choice::Ambiguous(_) => Failure::new("source.ambiguous"),
    }
}

/// The place of the finished file: the folder below the allowed folder, then the name.
pub(crate) fn final_place(d: &Snapshot) -> Place {
    let folder = d.target.folder.trim_matches('/');
    let path = if folder.is_empty() {
        d.name.clone()
    } else {
        format!("{folder}/{}", d.name)
    };
    Place {
        root: d.target.root.clone(),
        path,
    }
}

/// The unfinished file lies beside the final one: its name and `.dang-tai`.
pub(crate) fn partial_place(d: &Snapshot) -> Place {
    let place = final_place(d);
    Place {
        path: format!("{}{PARTIAL}", place.path),
        ..place
    }
}

#[async_trait]
impl Work for Transfer {
    async fn probe(&self, download: &Snapshot) -> Result<Probe, Failure> {
        let (source, lane) = choose(&self.registry, download).await?;
        let probed = source.probe(&download.request, lane.as_ref()).await;
        probed.map_err(failure_of)
    }

    async fn load(
        &self,
        download: &Snapshot,
        probe: Probe,
        mark: Option<Mark>,
        stop: Stop,
        report: Report,
    ) {
        let ended = self.attempt(download, (probe, mark), stop, &report).await;
        // What is on the disk is marked first; only then the end is told.
        report.signal(Signal::Checkpoint).await;
        self.lives().remove(&download.id);
        report
            .signal(match ended {
                Ok(Ended::Done) => Signal::Finished,
                Ok(Ended::Stopped) => Signal::Drained,
                Err(failure) => Signal::Failed(failure),
            })
            .await;
    }

    async fn progress(&self, download: &Snapshot) -> Option<(u64, Mark)> {
        let live = self.lives().get(&download.id).cloned()?;
        let (writer, size, validator, modified) = {
            let live = live.lock().await;
            (
                Arc::clone(&live.writer),
                live.size,
                live.validator.clone(),
                live.modified,
            )
        };
        let pieces = writer.lock().await.checkpoint().await.ok()?;
        let done = pieces.iter().map(|piece| piece.done).sum();
        let mark = Mark {
            version: 1,
            validator,
            size: Some(size),
            modified,
            pieces,
        };
        Some((done, mark))
    }

    async fn publish(&self, download: &Snapshot) -> Result<(), Failure> {
        self.publish_with(download, OnExisting::default()).await
    }

    async fn publish_with(&self, download: &Snapshot, rule: OnExisting) -> Result<(), Failure> {
        let (from, to) = (partial_place(download), final_place(download));
        let placed = self.files.publish(&from, &to, rule).await;
        placed.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use xd_core::control::{Desired, Plan, State, Target};
    use xd_core::planner::DEFAULT_MIN_SPLIT;
    use xd_core::source::Request;
    use xd_core::worker::{DEFAULT_CONNECTIONS_PER_FILE, DEFAULT_RANGE_REQUEST_SIZE};
    use xd_platform_files::DiskFiles;

    #[test]
    fn runtime_pool_config_keeps_eight_default_connections_and_tunable_splits() {
        let config = runtime_pool_config();
        assert_eq!(config.default_connections, DEFAULT_CONNECTIONS_PER_FILE);
        assert_eq!(config.min_split, DEFAULT_MIN_SPLIT);
        assert_eq!(
            config.range_request_size,
            DEFAULT_RANGE_REQUEST_SIZE
                - DEFAULT_RANGE_REQUEST_SIZE / u64::from(DEFAULT_CONNECTIONS_PER_FILE)
        );
        assert_eq!(
            config.race_policy.minimum_time_remaining,
            std::time::Duration::MAX
        );
        assert_eq!(config.race_policy.free_time_factor, u64::MAX);
    }

    #[tokio::test]
    async fn publish_uses_default_ask_and_publish_with_passes_rule() {
        let dir = tempfile::tempdir().unwrap();
        let files = Arc::new(DiskFiles::new(BTreeMap::from([(
            "downloads".into(),
            dir.path().to_path_buf(),
        )])));
        let transfer = Transfer::new(
            Arc::new(RwLock::new(Registry::default())),
            files,
            Arc::new(ProgressHub::new()),
        );
        let download = Snapshot {
            id: "dl_1".into(),
            name: "a.bin".into(),
            target: Target {
                root: "downloads".into(),
                folder: String::new(),
                name: Some("a.bin".into()),
            },
            request: Request::default(),
            desired: Desired::Running,
            state: State::Running,
            hold: None,
            paused_by: None,
            done: 3,
            size: Some(3),
            owner: "local".into(),
            by: "user".into(),
            group: None,
            plan: Plan::default(),
            failure: None,
            added_at: 1,
            revision: 1,
        };
        std::fs::write(dir.path().join("a.bin"), b"old").unwrap();
        std::fs::write(dir.path().join("a.bin.dang-tai"), b"new").unwrap();

        let err = transfer.publish(&download).await.unwrap_err();
        assert_eq!(err.code, "file.exists");
        assert_eq!(std::fs::read(dir.path().join("a.bin")).unwrap(), b"old");

        transfer
            .publish_with(&download, OnExisting::Replace)
            .await
            .unwrap();
        assert_eq!(std::fs::read(dir.path().join("a.bin")).unwrap(), b"new");
    }
}
