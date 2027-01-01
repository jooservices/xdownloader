//! The transfer side of the core: probes a link with the source that fits, loads the parts of the
//! file one after the other, writes them through the files of the platform, and says what is safe.
//! The planner with several connections comes with XDWL-133 and XDWL-138; until then one worker
//! loads each download.
mod layout;
mod meter;
mod piece;

use std::collections::HashMap;
use std::sync::{Arc, Mutex as Lock, PoisonError};

use async_trait::async_trait;
use tokio::sync::{Mutex, RwLock};
use xd_api_kit::ProgressHub;
use xd_core::control::{Failure, Snapshot, Stop};
use xd_core::files::{FileHandle, Files, OnExisting, Place, Removal};
use xd_core::lane::Lane;
use xd_core::module::{Choice, Registry};
use xd_core::resume::{Mark, SavedPiece, Validator};
use xd_core::source::{Probe, Source, Transfer as How};
use xd_core::supervisor::{Report, Work};
use xd_core::transition::Signal;
use xd_core::writer::Writer;

use layout::{Layout, decide, split};
use piece::{Ended, Job, failure_of};

/// The end of the name of a file that is not complete.
const PARTIAL: &str = ".dang-tai";

/// A file that is being written, and what the mark needs to know about it.
struct Live {
    writer: Writer,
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
            live: Lock::default(),
        }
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
        mut stop: Stop,
        report: &Report,
    ) -> Result<Ended, Failure> {
        let (source, lane) = choose(&self.registry, d).await?;
        let How::Ranged(ranged) = source.transfer() else {
            return Err(Failure::new("source.unsupported"));
        };
        let resumable = probe.resumable;
        let item = probe
            .items
            .into_iter()
            .next()
            .ok_or_else(|| Failure::new("source.missing"))?;
        let size = item
            .size
            .ok_or_else(|| Failure::new("source.size_unknown"))?;
        let layout = decide(mark.as_ref(), &item, size, resumable)?;
        let (handle, pieces) = self.open(&partial_place(d), size, layout).await?;
        let live = Arc::new(Mutex::new(Live {
            writer: Writer::new(handle, 0, pieces.clone()),
            size,
            validator: item.validator.clone(),
            modified: item.modified,
        }));
        self.lives().insert(d.id.clone(), live.clone());
        let job = Job {
            id: &d.id,
            source: ranged,
            lane: lane.as_ref(),
            request: &d.request,
            item: &item,
            live: &live,
            report,
            hub: &self.hub,
        };
        job.run(&pieces, &mut stop).await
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
        let mut live = live.lock().await;
        let pieces = live.writer.checkpoint().await.ok()?;
        let done = pieces.iter().map(|piece| piece.done).sum();
        let mark = Mark {
            version: 1,
            validator: live.validator.clone(),
            size: Some(live.size),
            modified: live.modified,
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
    use xd_core::source::Request;
    use xd_platform_files::DiskFiles;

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
