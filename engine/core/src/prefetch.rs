//! Prefetches the first bytes of a probed link while the add-link dialog is open.
//!
//! Each active draft loads up to [`MAX_PREFETCH_BYTES`] (64 MiB) into a temporary file through
//! [`Files`], then keeps its connection waiting until the user confirms (`adopt`), cancels
//! (`drop`), or [`DRAFT_TTL`] (10 minutes) elapses. At most [`MAX_ACTIVE_DRAFTS`] (3) drafts may
//! prefetch concurrently; additional probes do not start a prefetch.

use crate::{
    control::{ControlError, Failure, New},
    files::{FileHandle, Files, Place, Removal},
    hosts::HostLimits,
    lane::Lane,
    resume::SavedPiece,
    source::{ByteStream, Item, Opened, Probe, Request, Source, SourceError, Transfer},
    worker::{MAX_CHUNK_BYTES, PoolJob},
    writer::{Chunk, Writer},
};
use async_trait::async_trait;
use bytes::Bytes;
use std::{
    collections::HashMap,
    future::poll_fn,
    sync::{Arc, Mutex as StdMutex, PoisonError},
    time::Duration,
};
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
    time::Instant,
};

/// Maximum bytes loaded into a temporary file before the open stream waits (64 MiB).
pub const MAX_PREFETCH_BYTES: u64 = 64 * 1024 * 1024;
/// Maximum number of drafts that may prefetch at the same time.
pub const MAX_ACTIVE_DRAFTS: usize = 3;
/// Lifetime of an unconfirmed draft before its temporary file is deleted (10 minutes).
pub const DRAFT_TTL: Duration = Duration::from_secs(10 * 60);
/// Largest image size served as an inline preview (200 KB).
pub const MAX_PREVIEW_BYTES: u64 = 200_000;

const PREFETCH_SUFFIX: &str = ".prefetch";
const DEFAULT_TEMP_ROOT: &str = "downloads";
const DEFAULT_TEMP_DIR: &str = ".xdownloader-prefetch";
const DEFAULT_CHECKPOINT_INTERVAL: Duration = Duration::from_secs(2);
const DEFAULT_CHECKPOINT_BYTES: u64 = 1024 * 1024;

/// Configuration for [`PrefetchPool`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrefetchConfig {
    /// Maximum bytes loaded into the temporary file before holding the stream open.
    pub max_bytes: u64,
    /// Maximum number of concurrent prefetch drafts.
    pub max_drafts: usize,
    /// Time before an unused draft expires and its temporary file is deleted.
    pub ttl: Duration,
    /// Allowed folder root id used for temporary prefetch files.
    pub temp_root: String,
    /// Relative folder inside `temp_root` used for temporary prefetch files.
    pub temp_dir: String,
    /// Maximum time between periodic disk syncs while prefetching.
    pub checkpoint_interval: Duration,
    /// Maximum unsynced bytes before a periodic disk sync while prefetching.
    pub checkpoint_bytes: u64,
}

impl Default for PrefetchConfig {
    fn default() -> Self {
        Self {
            max_bytes: MAX_PREFETCH_BYTES,
            max_drafts: MAX_ACTIVE_DRAFTS,
            ttl: DRAFT_TTL,
            temp_root: DEFAULT_TEMP_ROOT.to_owned(),
            temp_dir: DEFAULT_TEMP_DIR.to_owned(),
            checkpoint_interval: DEFAULT_CHECKPOINT_INTERVAL,
            checkpoint_bytes: DEFAULT_CHECKPOINT_BYTES,
        }
    }
}

/// Synced temporary file and metadata handed off when a draft is adopted into a download.
pub struct Handoff {
    /// Draft identifier that was confirmed.
    pub draft: String,
    /// Original probed request.
    pub request: Request,
    /// Probed item metadata.
    pub item: Item,
    /// Whether the source reported range support during probing.
    pub resumable: bool,
    /// Temporary file holding the synced prefetched bytes.
    pub place: Place,
    /// Synced pieces describing every byte safe on disk in `place`.
    pub pieces: Vec<SavedPiece>,
    /// Open stream still waiting when adoption occurred, if any.
    pub stream: Option<ByteStream>,
    /// Any trailing bytes already read from `stream` beyond [`PrefetchConfig::max_bytes`].
    pub buffered: Bytes,
}

impl Handoff {
    /// Builds a [`PoolJob`] so [`crate::worker::ConnectionPool`] downloads only the bytes not yet
    /// covered by `self.pieces`, reusing the temporary file handle and respecting `host_limits`.
    pub fn into_pool_job(
        self,
        source: Arc<dyn Source>,
        lane: Arc<dyn Lane>,
        handle: Box<dyn FileHandle>,
        attempt: u32,
        host: Option<String>,
        host_limits: Option<Arc<dyn HostLimits>>,
    ) -> PoolJob {
        let writer = Arc::new(Mutex::new(Writer::new(
            handle,
            attempt,
            self.pieces.clone(),
        )));
        PoolJob {
            source,
            request: self.request,
            item: self.item,
            lane,
            writer,
            pieces: self.pieces,
            resumable: self.resumable,
            progress: None,
            host,
            host_limits,
            user_rule: None,
        }
    }
}

/// Receives a confirmed download along with its prefetched temporary file and synced pieces.
#[async_trait]
pub trait Adopter: Send + Sync {
    /// Registers and starts `new` taking ownership of `handoff`, returning the new download id.
    async fn adopt(&self, new: New, handoff: Handoff) -> Result<String, ControlError>;
}

/// Whether a probe started a background prefetch or stayed probe-only due to limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartOutcome {
    /// Background prefetch started for this draft.
    Started,
    /// Prefetching was skipped (for example, three drafts are already active or the source is
    /// managed); the probe itself still succeeded.
    ProbeOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StopSignal {
    Run,
    Adopt,
    Drop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoaderStatus {
    Loading,
    Complete,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LoaderProgress {
    done: u64,
    status: LoaderStatus,
}

struct LoadedData {
    pieces: Vec<SavedPiece>,
    stream: Option<ByteStream>,
    buffered: Bytes,
}

struct RunningLoader {
    stop_tx: watch::Sender<StopSignal>,
    task: JoinHandle<LoadedData>,
}

/// One taken prefetch draft for an open add-link dialog.
pub struct Prefetch {
    /// Draft identifier returned by probing.
    pub draft: String,
    /// Probed request.
    pub request: Request,
    /// Pieces safely synced to disk in `place`.
    pub pieces: Vec<SavedPiece>,
    /// Temporary file managed through [`Files`].
    pub place: Place,
    /// Instant after which the draft expires.
    pub expires: Instant,
    item: Item,
    resumable: bool,
    files: Arc<dyn Files>,
    adopter: Arc<dyn Adopter>,
    stream: Option<ByteStream>,
    buffered: Bytes,
}

impl std::fmt::Debug for Prefetch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prefetch")
            .field("draft", &self.draft)
            .field("request", &self.request)
            .field("pieces", &self.pieces)
            .field("place", &self.place)
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

impl Prefetch {
    /// Hands the prefetched temporary file and synced pieces over to a new download.
    ///
    /// If the draft has already expired or the adopter rejects `new`, the temporary file is
    /// deleted before returning the error.
    pub async fn adopt(self, new: New) -> Result<String, ControlError> {
        let Self {
            draft,
            request,
            pieces,
            place,
            expires,
            item,
            resumable,
            files,
            adopter,
            stream,
            buffered,
        } = self;

        if Instant::now() >= expires {
            drop(stream);
            let _ = files.remove(&place, Removal::Delete).await;
            return Err(ControlError::NotFound);
        }

        let handoff = Handoff {
            draft,
            request,
            item,
            resumable,
            place: place.clone(),
            pieces,
            stream,
            buffered,
        };
        match adopter.adopt(new, handoff).await {
            Ok(id) => Ok(id),
            Err(error) => {
                let _ = files.remove(&place, Removal::Delete).await;
                Err(error)
            }
        }
    }

    /// Closes any waiting connection and deletes the temporary file.
    pub async fn drop(self) {
        let Self {
            place,
            files,
            stream,
            ..
        } = self;
        drop(stream);
        let _ = files.remove(&place, Removal::Delete).await;
    }
}

async fn finish_loader(
    loader: RunningLoader,
    signal: StopSignal,
    fallback: Vec<SavedPiece>,
) -> LoadedData {
    let _ = loader.stop_tx.send(signal);
    match loader.task.await {
        Ok(data) => data,
        Err(_) => LoadedData {
            pieces: fallback,
            stream: None,
            buffered: Bytes::new(),
        },
    }
}

struct DraftStart {
    draft: String,
    request: Request,
    item: Item,
    resumable: bool,
    place: Place,
    file: Box<dyn FileHandle>,
    stream: ByteStream,
}

struct ActiveEntry {
    draft: String,
    request: Request,
    item: Item,
    resumable: bool,
    place: Place,
    expires: Instant,
    loader: RunningLoader,
    progress_rx: watch::Receiver<LoaderProgress>,
    cancel_expiry: watch::Sender<bool>,
}

enum Slot {
    Reserved,
    Active(Box<ActiveEntry>),
}

struct PoolInner {
    config: PrefetchConfig,
    files: Arc<dyn Files>,
    adopter: Arc<dyn Adopter>,
    slots: StdMutex<HashMap<String, Slot>>,
}

impl PoolInner {
    fn lock_slots(&self) -> std::sync::MutexGuard<'_, HashMap<String, Slot>> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn expire(&self, draft: &str) {
        let entry = {
            let mut slots = self.lock_slots();
            match slots.get(draft) {
                Some(Slot::Active(active)) if Instant::now() >= active.expires => {
                    take_active(slots.remove(draft))
                }
                _ => None,
            }
        };
        if let Some(active) = entry {
            let _ = active.cancel_expiry.send(true);
            let _ = finish_loader(active.loader, StopSignal::Drop, Vec::new()).await;
            let _ = self.files.remove(&active.place, Removal::Delete).await;
        }
    }
}

/// Manages active prefetch drafts, enforcing the 3-draft limit, 64 MiB byte cap, and 10-minute
/// automatic expiry.
#[derive(Clone)]
pub struct PrefetchPool {
    inner: Arc<PoolInner>,
}

impl PrefetchPool {
    /// Creates a new prefetch pool using `files` for temporary storage and `adopter` when a user
    /// confirms a draft.
    pub fn new(config: PrefetchConfig, files: Arc<dyn Files>, adopter: Arc<dyn Adopter>) -> Self {
        Self {
            inner: Arc::new(PoolInner {
                config,
                files,
                adopter,
                slots: StdMutex::default(),
            }),
        }
    }

    /// Number of drafts currently active (or being initialized) in the pool.
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.inner.lock_slots().len()
    }

    /// Whether `draft` is currently tracked and not yet expired.
    #[must_use]
    pub fn contains(&self, draft: &str) -> bool {
        let now = Instant::now();
        self.inner
            .lock_slots()
            .get(draft)
            .is_some_and(|slot| match slot {
                Slot::Reserved => true,
                Slot::Active(entry) => now < entry.expires,
            })
    }

    /// Builds the temporary [`Place`] inside the configured folder for `draft`.
    ///
    /// # Errors
    /// Returns `disk.outside` if `draft` is empty or contains path separators or unsafe characters.
    pub fn temp_place(&self, draft: &str) -> Result<Place, Failure> {
        validate_draft_id(draft)?;
        let dir = self.inner.config.temp_dir.trim_matches('/');
        let path = if dir.is_empty() {
            format!("{draft}{PREFETCH_SUFFIX}")
        } else {
            format!("{dir}/{draft}{PREFETCH_SUFFIX}")
        };
        Ok(Place {
            root: self.inner.config.temp_root.clone(),
            path,
        })
    }

    /// Whether `path` belongs to this pool's temporary prefetch folder and naming convention.
    #[must_use]
    pub fn is_prefetch_path(&self, path: &str) -> bool {
        let normalized = path.trim_matches('/');
        if !normalized.ends_with(PREFETCH_SUFFIX) {
            return false;
        }
        let dir = self.inner.config.temp_dir.trim_matches('/');
        if dir.is_empty() {
            !normalized.contains('/')
        } else {
            normalized
                .strip_prefix(dir)
                .and_then(|rest| rest.strip_prefix('/'))
                .is_some_and(|file| !file.contains('/'))
        }
    }

    /// Starts prefetching from an already-open server response stream.
    ///
    /// Returns [`StartOutcome::ProbeOnly`] without creating a file when the pool already holds
    /// [`PrefetchConfig::max_drafts`] active drafts.
    ///
    /// # Errors
    /// Returns `disk.outside` for an invalid draft id, `link.invalid` for a duplicate draft id,
    /// `source.no_ranges` if `opened.start != 0`, or a [`Files`] failure if temporary file
    /// creation fails.
    pub async fn start_from_opened(
        &self,
        draft: String,
        request: Request,
        item: Item,
        resumable: bool,
        opened: Opened,
    ) -> Result<StartOutcome, Failure> {
        if opened.start != 0 {
            return Err(Failure::new("source.no_ranges"));
        }
        let place = self.temp_place(&draft)?;
        if !self.reserve_slot(&draft)? {
            return Ok(StartOutcome::ProbeOnly);
        }
        let file = match self.inner.files.create(&place, item.size).await {
            Ok(handle) => handle,
            Err(error) => {
                self.release_reservation(&draft);
                return Err(error);
            }
        };
        self.activate_draft(DraftStart {
            draft,
            request,
            item,
            resumable,
            place,
            file,
            stream: opened.stream,
        });
        Ok(StartOutcome::Started)
    }

    /// Starts prefetching from a probed [`Source`] over `lane`.
    ///
    /// Managed sources, empty probes, and probes arriving when the pool is full return
    /// [`StartOutcome::ProbeOnly`].
    ///
    /// # Errors
    /// Returns a [`Failure`] if the draft id is invalid or duplicated, opening the source fails,
    /// or creating the temporary file fails.
    pub async fn start_from_source(
        &self,
        draft: String,
        request: Request,
        probe: &Probe,
        source: Arc<dyn Source>,
        lane: Arc<dyn Lane>,
    ) -> Result<StartOutcome, Failure> {
        let Some(item) = probe.items.first().cloned() else {
            return Ok(StartOutcome::ProbeOnly);
        };
        let Transfer::Ranged(ranged) = source.transfer() else {
            return Ok(StartOutcome::ProbeOnly);
        };
        let place = self.temp_place(&draft)?;
        if !self.reserve_slot(&draft)? {
            return Ok(StartOutcome::ProbeOnly);
        }
        let stream = match open_prefetch_stream(
            ranged,
            &request,
            &item,
            lane.as_ref(),
            self.inner.config.max_bytes,
        )
        .await
        {
            Ok(stream) => stream,
            Err(error) => {
                self.release_reservation(&draft);
                return Err(error);
            }
        };
        let file = match self.inner.files.create(&place, item.size).await {
            Ok(handle) => handle,
            Err(error) => {
                self.release_reservation(&draft);
                return Err(error);
            }
        };
        self.activate_draft(DraftStart {
            draft,
            request,
            item,
            resumable: probe.resumable,
            place,
            file,
            stream,
        });
        Ok(StartOutcome::Started)
    }

    /// Takes an active draft out of the pool, stopping its background reader and syncing all
    /// written bytes so [`Prefetch::pieces`] reflects everything safe on disk.
    pub async fn take(&self, draft: &str) -> Option<Prefetch> {
        let active = self.remove_active(draft)?;
        let _ = active.cancel_expiry.send(true);
        if Instant::now() >= active.expires {
            let _ = finish_loader(active.loader, StopSignal::Drop, Vec::new()).await;
            let _ = self
                .inner
                .files
                .remove(&active.place, Removal::Delete)
                .await;
            return None;
        }
        let initial = initial_pieces(active.item.size);
        let loaded = finish_loader(active.loader, StopSignal::Adopt, initial).await;
        Some(Prefetch {
            draft: active.draft,
            request: active.request,
            pieces: loaded.pieces,
            place: active.place,
            expires: active.expires,
            item: active.item,
            resumable: active.resumable,
            files: Arc::clone(&self.inner.files),
            adopter: Arc::clone(&self.inner.adopter),
            stream: loaded.stream,
            buffered: loaded.buffered,
        })
    }

    /// Takes `draft` and adopts it into a new download.
    ///
    /// # Errors
    /// Returns [`ControlError::NotFound`] if `draft` is missing or expired, or forwards any error
    /// returned by [`Adopter::adopt`].
    pub async fn adopt(&self, draft: &str, new: New) -> Result<String, ControlError> {
        let prefetch = self.take(draft).await.ok_or(ControlError::NotFound)?;
        prefetch.adopt(new).await
    }

    /// Cancels `draft` and deletes its temporary file, returning `true` if a draft was removed.
    pub async fn drop_draft(&self, draft: &str) -> bool {
        let Some(active) = self.remove_active(draft) else {
            return false;
        };
        let _ = active.cancel_expiry.send(true);
        let _ = finish_loader(active.loader, StopSignal::Drop, Vec::new()).await;
        let _ = self
            .inner
            .files
            .remove(&active.place, Removal::Delete)
            .await;
        true
    }

    /// Cancels all active drafts and deletes their temporary files.
    pub async fn drop_all(&self) {
        let entries: Vec<ActiveEntry> = {
            let mut slots = self.inner.lock_slots();
            slots
                .drain()
                .filter_map(|(_, slot)| take_active(Some(slot)))
                .collect()
        };
        for active in entries {
            let _ = active.cancel_expiry.send(true);
            let _ = finish_loader(active.loader, StopSignal::Drop, Vec::new()).await;
            let _ = self
                .inner
                .files
                .remove(&active.place, Removal::Delete)
                .await;
        }
    }

    /// Deletes leftover temporary prefetch files from a previous engine run, returning how many
    /// were removed.
    pub async fn cleanup_on_start(&self, stale: impl IntoIterator<Item = Place>) -> usize {
        let mut removed = 0;
        for place in stale {
            if self
                .inner
                .files
                .remove(&place, Removal::Delete)
                .await
                .is_ok()
            {
                removed += 1;
            }
        }
        removed
    }

    /// Reads inline preview bytes for an active image draft up to [`MAX_PREVIEW_BYTES`] (200 KB).
    ///
    /// # Errors
    /// Returns `probe.missing` when the draft does not exist or expired, `probe.not_picture` when
    /// the draft is not an `image/*` resource or exceeds 200 KB, or a [`Files`] failure if reading
    /// the temporary file fails.
    pub async fn preview_content(&self, draft: &str) -> Result<Bytes, Failure> {
        let (place, mut progress_rx) = self.preview_target(draft)?;
        let len = wait_preview_ready(&mut progress_rx).await?;
        if len == 0 {
            return Ok(Bytes::new());
        }
        let handle = self.inner.files.open(&place).await?;
        let count = u32::try_from(len).map_err(|_| Failure::new("probe.not_picture"))?;
        handle.read_at(0, count).await
    }

    fn preview_target(
        &self,
        draft: &str,
    ) -> Result<(Place, watch::Receiver<LoaderProgress>), Failure> {
        let now = Instant::now();
        let slots = self.inner.lock_slots();
        let Some(Slot::Active(entry)) = slots.get(draft) else {
            return Err(Failure::new("probe.missing"));
        };
        if now >= entry.expires {
            return Err(Failure::new("probe.missing"));
        }
        if !is_picture(&entry.item) || entry.item.size.is_some_and(|size| size > MAX_PREVIEW_BYTES)
        {
            return Err(Failure::new("probe.not_picture"));
        }
        Ok((entry.place.clone(), entry.progress_rx.clone()))
    }

    fn reserve_slot(&self, draft: &str) -> Result<bool, Failure> {
        let mut slots = self.inner.lock_slots();
        if slots.contains_key(draft) {
            return Err(Failure::new("link.invalid"));
        }
        if slots.len() >= self.inner.config.max_drafts {
            return Ok(false);
        }
        slots.insert(draft.to_owned(), Slot::Reserved);
        Ok(true)
    }

    fn release_reservation(&self, draft: &str) {
        let mut slots = self.inner.lock_slots();
        if matches!(slots.get(draft), Some(Slot::Reserved)) {
            slots.remove(draft);
        }
    }

    fn remove_active(&self, draft: &str) -> Option<ActiveEntry> {
        let mut slots = self.inner.lock_slots();
        if matches!(slots.get(draft), Some(Slot::Active(_))) {
            take_active(slots.remove(draft))
        } else {
            None
        }
    }

    fn activate_draft(&self, start: DraftStart) {
        let DraftStart {
            draft,
            request,
            item,
            resumable,
            place,
            file,
            stream,
        } = start;
        let expires = Instant::now() + self.inner.config.ttl;
        let (stop_tx, stop_rx) = watch::channel(StopSignal::Run);
        let (progress_tx, progress_rx) = watch::channel(LoaderProgress {
            done: 0,
            status: LoaderStatus::Loading,
        });
        let config = self.inner.config.clone();
        let size = item.size;
        let task = tokio::spawn(run_loader(file, stream, size, config, stop_rx, progress_tx));
        let (cancel_expiry, mut cancel_rx) = watch::channel(false);
        let inner = Arc::clone(&self.inner);
        let expiry_draft = draft.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = tokio::time::sleep_until(expires) => inner.expire(&expiry_draft).await,
                () = wait_cancelled(&mut cancel_rx) => {}
            }
        });
        let entry = ActiveEntry {
            draft: draft.clone(),
            request,
            item,
            resumable,
            place,
            expires,
            loader: RunningLoader { stop_tx, task },
            progress_rx,
            cancel_expiry,
        };
        self.inner
            .lock_slots()
            .insert(draft, Slot::Active(Box::new(entry)));
    }
}

fn take_active(slot: Option<Slot>) -> Option<ActiveEntry> {
    match slot {
        Some(Slot::Active(entry)) => Some(*entry),
        _ => None,
    }
}

fn validate_draft_id(draft: &str) -> Result<(), Failure> {
    let valid = !draft.is_empty()
        && draft
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if valid {
        Ok(())
    } else {
        Err(Failure::new("disk.outside"))
    }
}

fn is_picture(item: &Item) -> bool {
    item.content_type.as_deref().is_some_and(|kind| {
        kind.trim().len() >= 6 && kind.trim()[..6].eq_ignore_ascii_case("image/")
    })
}

async fn wait_preview_ready(
    progress_rx: &mut watch::Receiver<LoaderProgress>,
) -> Result<u64, Failure> {
    loop {
        let current = *progress_rx.borrow_and_update();
        if current.done > MAX_PREVIEW_BYTES {
            return Err(Failure::new("probe.not_picture"));
        }
        match current.status {
            LoaderStatus::Complete => return Ok(current.done),
            LoaderStatus::Failed => return Err(Failure::new("probe.missing")),
            LoaderStatus::Loading => {
                if progress_rx.changed().await.is_err() {
                    return Err(Failure::new("probe.missing"));
                }
            }
        }
    }
}

async fn open_prefetch_stream(
    ranged: &dyn crate::source::RangedSource,
    request: &Request,
    item: &Item,
    lane: &dyn Lane,
    max_bytes: u64,
) -> Result<ByteStream, Failure> {
    if item.size == Some(0) {
        return Ok(Box::pin(EmptyStream));
    }
    let end = item.size.unwrap_or(max_bytes);
    let opened = ranged
        .open(request, item, 0..end, lane)
        .await
        .map_err(source_failure)?;
    if opened.start != 0 {
        return Err(Failure::new("source.no_ranges"));
    }
    Ok(opened.stream)
}

fn source_failure(error: SourceError) -> Failure {
    match error {
        SourceError::AuthRequired => Failure::new("source.sign_in"),
        SourceError::Changed => Failure::new("source.changed"),
        SourceError::Permanent(failure) => failure,
        SourceError::Transient { .. } => Failure::new("source.unreachable"),
    }
}

struct EmptyStream;

impl futures_core::Stream for EmptyStream {
    type Item = Result<Bytes, SourceError>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        std::task::Poll::Ready(None)
    }
}

fn initial_pieces(size: Option<u64>) -> Vec<SavedPiece> {
    match size {
        Some(0) => Vec::new(),
        Some(total) => vec![SavedPiece {
            start: 0,
            end: total,
            done: 0,
        }],
        None => vec![SavedPiece {
            start: 0,
            end: u64::MAX,
            done: 0,
        }],
    }
}

struct LoaderCursor {
    offset: u64,
    since_sync: u64,
    last_sync: Instant,
    synced: Vec<SavedPiece>,
    buffered: Bytes,
    eof: bool,
    failed: bool,
}

async fn run_loader(
    file: Box<dyn FileHandle>,
    stream: ByteStream,
    size: Option<u64>,
    config: PrefetchConfig,
    mut stop_rx: watch::Receiver<StopSignal>,
    progress_tx: watch::Sender<LoaderProgress>,
) -> LoadedData {
    if size == Some(0) {
        drop(file);
        let _ = progress_tx.send(LoaderProgress {
            done: 0,
            status: LoaderStatus::Complete,
        });
        return LoadedData {
            pieces: Vec::new(),
            stream: None,
            buffered: Bytes::new(),
        };
    }

    let initial = initial_pieces(size);
    let mut writer = Writer::new(file, 1, initial.clone());
    let mut cursor = LoaderCursor {
        offset: 0,
        since_sync: 0,
        last_sync: Instant::now(),
        synced: initial,
        buffered: Bytes::new(),
        eof: false,
        failed: false,
    };
    let mut stream_opt = Some(stream);
    drive_reads(
        &mut writer,
        &mut stream_opt,
        &config,
        &mut stop_rx,
        &progress_tx,
        &mut cursor,
    )
    .await;

    finalize_loader(
        writer,
        stream_opt,
        size,
        config.max_bytes,
        &mut stop_rx,
        &progress_tx,
        cursor,
    )
    .await
}

async fn drive_reads(
    writer: &mut Writer,
    stream_opt: &mut Option<ByteStream>,
    config: &PrefetchConfig,
    stop_rx: &mut watch::Receiver<StopSignal>,
    progress_tx: &watch::Sender<LoaderProgress>,
    cursor: &mut LoaderCursor,
) {
    while cursor.offset < config.max_bytes && *stop_rx.borrow() == StopSignal::Run {
        let Some(stream) = stream_opt.as_mut() else {
            break;
        };
        let next = next_chunk(stream, stop_rx).await;
        if !handle_stream_item(writer, next, config, progress_tx, cursor).await {
            if cursor.eof || cursor.failed {
                *stream_opt = None;
            }
            break;
        }
    }
}

async fn handle_stream_item(
    writer: &mut Writer,
    item: Option<Option<Result<Bytes, SourceError>>>,
    config: &PrefetchConfig,
    progress_tx: &watch::Sender<LoaderProgress>,
    cursor: &mut LoaderCursor,
) -> bool {
    let Some(event) = item else {
        return false;
    };
    let Some(result) = event else {
        cursor.eof = true;
        return false;
    };
    let Ok(chunk) = result else {
        cursor.failed = true;
        return false;
    };
    if !write_bounded(writer, chunk, config.max_bytes, cursor).await {
        cursor.failed = true;
        return false;
    }
    checkpoint_if_due(writer, config, progress_tx, cursor).await
}

async fn write_bounded(
    writer: &mut Writer,
    chunk: Bytes,
    max_bytes: u64,
    cursor: &mut LoaderCursor,
) -> bool {
    if chunk.is_empty() {
        return true;
    }
    let room = usize::try_from(max_bytes.saturating_sub(cursor.offset)).unwrap_or(usize::MAX);
    let take = chunk.len().min(room);
    if take < chunk.len() {
        cursor.buffered = chunk.slice(take..);
    }
    let to_write = chunk.slice(..take);
    for start in (0..to_write.len()).step_by(MAX_CHUNK_BYTES) {
        let end = (start + MAX_CHUNK_BYTES).min(to_write.len());
        let piece = to_write.slice(start..end);
        let len = piece.len() as u64;
        if writer
            .write(Chunk {
                offset: cursor.offset,
                data: piece,
                attempt: 1,
            })
            .await
            .is_err()
        {
            return false;
        }
        cursor.offset = cursor.offset.saturating_add(len);
        cursor.since_sync = cursor.since_sync.saturating_add(len);
    }
    true
}

async fn checkpoint_if_due(
    writer: &mut Writer,
    config: &PrefetchConfig,
    progress_tx: &watch::Sender<LoaderProgress>,
    cursor: &mut LoaderCursor,
) -> bool {
    let due = cursor.since_sync >= config.checkpoint_bytes
        || cursor.last_sync.elapsed() >= config.checkpoint_interval;
    if !due {
        return true;
    }
    match writer.checkpoint().await {
        Ok(pieces) => {
            let done = total_done(&pieces);
            cursor.synced = pieces;
            cursor.since_sync = 0;
            cursor.last_sync = Instant::now();
            let _ = progress_tx.send(LoaderProgress {
                done,
                status: LoaderStatus::Loading,
            });
            true
        }
        Err(_) => {
            cursor.failed = true;
            false
        }
    }
}

async fn finalize_loader(
    mut writer: Writer,
    stream_opt: Option<ByteStream>,
    size: Option<u64>,
    max_bytes: u64,
    stop_rx: &mut watch::Receiver<StopSignal>,
    progress_tx: &watch::Sender<LoaderProgress>,
    mut cursor: LoaderCursor,
) -> LoadedData {
    if *stop_rx.borrow() == StopSignal::Drop {
        drop(writer);
        drop(stream_opt);
        let _ = progress_tx.send(LoaderProgress {
            done: total_done(&cursor.synced),
            status: LoaderStatus::Failed,
        });
        return LoadedData {
            pieces: Vec::new(),
            stream: None,
            buffered: Bytes::new(),
        };
    }

    if let Ok(pieces) = writer.checkpoint().await {
        cursor.synced = pieces;
    }
    drop(writer);

    if cursor.eof
        && size.is_none()
        && let Some(first) = cursor.synced.first_mut()
    {
        first.end = first.done;
    }
    let done = total_done(&cursor.synced);
    let status = if cursor.eof {
        LoaderStatus::Complete
    } else if cursor.failed {
        LoaderStatus::Failed
    } else {
        LoaderStatus::Loading
    };
    let _ = progress_tx.send(LoaderProgress { done, status });

    // Once the prefetch cap is reached, hold the connection open until adopted or dropped.
    if cursor.offset >= max_bytes && stream_opt.is_some() && *stop_rx.borrow() == StopSignal::Run {
        wait_stop(stop_rx).await;
    }
    if *stop_rx.borrow() == StopSignal::Drop {
        drop(stream_opt);
        return LoadedData {
            pieces: Vec::new(),
            stream: None,
            buffered: Bytes::new(),
        };
    }
    LoadedData {
        pieces: cursor.synced,
        stream: stream_opt,
        buffered: cursor.buffered,
    }
}

async fn next_chunk(
    stream: &mut ByteStream,
    stop_rx: &mut watch::Receiver<StopSignal>,
) -> Option<Option<Result<Bytes, SourceError>>> {
    tokio::select! {
        item = poll_fn(|cx| stream.as_mut().poll_next(cx)) => Some(item),
        () = wait_stop(stop_rx) => None,
    }
}

async fn wait_stop(stop_rx: &mut watch::Receiver<StopSignal>) {
    let _ = stop_rx.wait_for(|signal| *signal != StopSignal::Run).await;
}

async fn wait_cancelled(cancel_rx: &mut watch::Receiver<bool>) {
    let _ = cancel_rx.wait_for(|cancelled| *cancelled).await;
}

fn total_done(pieces: &[SavedPiece]) -> u64 {
    pieces.iter().map(|piece| piece.done).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        lane::{Endpoint, LaneError, Stream as Connection},
        source::{Fit, RangedSource},
    };
    use std::{
        ops::Range,
        pin::Pin,
        sync::atomic::{AtomicBool, Ordering},
        task::{Context, Poll},
    };

    struct DummyLane;

    #[async_trait]
    impl Lane for DummyLane {
        fn id(&self) -> &str {
            "direct"
        }
        async fn lookup(&self, _host: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
            Ok(None)
        }
        async fn connect(&self, _to: &Endpoint) -> Result<Box<dyn Connection>, LaneError> {
            Err(LaneError::Refused)
        }
    }

    struct VecStream(Vec<Result<Bytes, SourceError>>);

    impl futures_core::Stream for VecStream {
        type Item = Result<Bytes, SourceError>;
        fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            if self.0.is_empty() {
                Poll::Ready(None)
            } else {
                Poll::Ready(Some(self.0.remove(0)))
            }
        }
    }

    #[derive(Default)]
    struct StubFiles {
        files: StdMutex<HashMap<Place, Vec<u8>>>,
        fail_create: AtomicBool,
        fail_write: AtomicBool,
        fail_sync: AtomicBool,
    }

    struct StubHandle {
        place: Place,
        owner: Arc<StubFiles>,
    }

    #[async_trait]
    impl FileHandle for StubHandle {
        async fn write_at(&self, offset: u64, data: Bytes) -> Result<(), Failure> {
            if self.owner.fail_write.load(Ordering::SeqCst) {
                return Err(Failure::new("disk.full"));
            }
            let mut map = self.owner.files.lock().unwrap();
            let buf = map.entry(self.place.clone()).or_default();
            let start = usize::try_from(offset).unwrap();
            let end = start + data.len();
            if buf.len() < end {
                buf.resize(end, 0);
            }
            buf[start..end].copy_from_slice(&data);
            Ok(())
        }
        async fn read_at(&self, offset: u64, len: u32) -> Result<Bytes, Failure> {
            let map = self.owner.files.lock().unwrap();
            let Some(buf) = map.get(&self.place) else {
                return Err(Failure::new("file.missing"));
            };
            let start = usize::try_from(offset).unwrap().min(buf.len());
            let end = (start + len as usize).min(buf.len());
            Ok(Bytes::copy_from_slice(&buf[start..end]))
        }
        async fn sync(&self) -> Result<(), Failure> {
            if self.owner.fail_sync.load(Ordering::SeqCst) {
                return Err(Failure::new("disk.failed"));
            }
            Ok(())
        }
    }

    struct SharedStubFiles(Arc<StubFiles>);

    #[async_trait]
    impl Files for SharedStubFiles {
        async fn create(
            &self,
            at: &Place,
            size: Option<u64>,
        ) -> Result<Box<dyn FileHandle>, Failure> {
            if self.0.fail_create.load(Ordering::SeqCst) {
                return Err(Failure::new("disk.full"));
            }
            let len = usize::try_from(size.unwrap_or(0)).unwrap_or(0);
            self.0
                .files
                .lock()
                .unwrap()
                .insert(at.clone(), vec![0; len]);
            Ok(Box::new(StubHandle {
                place: at.clone(),
                owner: Arc::clone(&self.0),
            }))
        }
        async fn open(&self, at: &Place) -> Result<Box<dyn FileHandle>, Failure> {
            if !self.0.files.lock().unwrap().contains_key(at) {
                return Err(Failure::new("file.missing"));
            }
            Ok(Box::new(StubHandle {
                place: at.clone(),
                owner: Arc::clone(&self.0),
            }))
        }
        async fn publish(
            &self,
            _from: &Place,
            to: &Place,
            _rule: crate::files::OnExisting,
        ) -> Result<Place, Failure> {
            Ok(to.clone())
        }
        async fn remove(&self, at: &Place, _how: Removal) -> Result<(), Failure> {
            self.0
                .files
                .lock()
                .unwrap()
                .remove(at)
                .map(|_| ())
                .ok_or_else(|| Failure::new("file.missing"))
        }
        async fn free(&self, _root: &str) -> Result<u64, Failure> {
            Ok(1024 * 1024)
        }
    }

    struct OkAdopter;

    #[async_trait]
    impl Adopter for OkAdopter {
        async fn adopt(&self, _new: New, handoff: Handoff) -> Result<String, ControlError> {
            Ok(format!("dl_{}", handoff.draft))
        }
    }

    struct ErrorSource {
        error: fn() -> SourceError,
        bad_start: bool,
    }

    #[async_trait]
    impl Source for ErrorSource {
        fn id(&self) -> &str {
            "err"
        }
        fn fit(&self, _req: &Request) -> Fit {
            Fit::Generic
        }
        async fn probe(&self, _req: &Request, _lane: &dyn Lane) -> Result<Probe, SourceError> {
            Ok(Probe {
                items: vec![item_of(Some(10), None)],
                resumable: true,
            })
        }
        fn transfer(&self) -> Transfer<'_> {
            Transfer::Ranged(self)
        }
    }

    #[async_trait]
    impl RangedSource for ErrorSource {
        async fn open(
            &self,
            _req: &Request,
            _item: &Item,
            _range: Range<u64>,
            _lane: &dyn Lane,
        ) -> Result<Opened, SourceError> {
            if self.bad_start {
                return Ok(Opened {
                    stream: Box::pin(EmptyStream),
                    start: 5,
                    size: Some(10),
                    validator: None,
                });
            }
            Err((self.error)())
        }
    }

    fn item_of(size: Option<u64>, content_type: Option<&str>) -> Item {
        Item {
            name: "f.bin".into(),
            size,
            validator: None,
            modified: None,
            content_type: content_type.map(str::to_owned),
            digests: Vec::new(),
            mirrors: Vec::new(),
        }
    }

    fn make_pool(config: PrefetchConfig) -> (PrefetchPool, Arc<StubFiles>) {
        let raw = Arc::new(StubFiles::default());
        let files: Arc<dyn Files> = Arc::new(SharedStubFiles(Arc::clone(&raw)));
        (PrefetchPool::new(config, files, Arc::new(OkAdopter)), raw)
    }

    #[tokio::test(start_paused = true)]
    async fn root_temp_dir_paths_and_debug_redaction() {
        let (pool, _files) = make_pool(PrefetchConfig {
            temp_dir: String::new(),
            ..PrefetchConfig::default()
        });
        let place = pool.temp_place("dr_root").unwrap();
        assert_eq!(place.path, "dr_root.prefetch");
        assert!(pool.is_prefetch_path("dr_root.prefetch"));
        assert!(!pool.is_prefetch_path("nested/dr_root.prefetch"));
        assert!(!pool.is_prefetch_path("dr_root.bin"));

        let req = Request {
            link: "https://secret.example/file?token=supersecret".into(),
            headers: vec![("Cookie".into(), "sid=topsecret".into())],
            ..Request::default()
        };
        pool.start_from_opened(
            "dr_root".into(),
            req,
            item_of(Some(0), Some("image/png")),
            true,
            Opened {
                stream: Box::pin(EmptyStream),
                start: 0,
                size: Some(0),
                validator: None,
            },
        )
        .await
        .unwrap();
        assert!(pool.contains("dr_root"));
        assert!(!pool.contains("dr_other"));
        assert_eq!(pool.preview_content("dr_root").await.unwrap(), Bytes::new());
        let prefetch = pool.take("dr_root").await.unwrap();
        let debug = format!("{prefetch:?}");
        assert!(!debug.contains("supersecret"));
        assert!(!debug.contains("topsecret"));
        prefetch.drop().await;
    }

    #[tokio::test(start_paused = true)]
    async fn start_errors_release_slots_and_empty_or_duplicate_cases_are_handled() {
        let (pool, raw) = make_pool(PrefetchConfig::default());
        let lane: Arc<dyn Lane> = Arc::new(DummyLane);
        let req = Request::default();

        // Empty probe items -> ProbeOnly
        let empty_probe = Probe {
            items: Vec::new(),
            resumable: true,
        };
        let src: Arc<dyn Source> = Arc::new(ErrorSource {
            error: || SourceError::AuthRequired,
            bad_start: false,
        });
        assert_eq!(
            pool.start_from_source(
                "dr_empty".into(),
                req.clone(),
                &empty_probe,
                src,
                lane.clone()
            )
            .await
            .unwrap(),
            StartOutcome::ProbeOnly
        );

        // Source errors map cleanly and release slot reservations
        type ErrorCase = (fn() -> SourceError, bool, &'static str);
        let cases: &[ErrorCase] = &[
            (|| SourceError::AuthRequired, false, "source.sign_in"),
            (|| SourceError::Changed, false, "source.changed"),
            (
                || SourceError::Transient {
                    reason: crate::source::TransientReason::Interrupted,
                    retry_after_secs: None,
                },
                false,
                "source.unreachable",
            ),
            (
                || SourceError::Permanent(Failure::new("source.missing")),
                false,
                "source.missing",
            ),
            (|| SourceError::AuthRequired, true, "source.no_ranges"),
        ];
        for (idx, (err_fn, bad_start, code)) in cases.iter().enumerate() {
            let src: Arc<dyn Source> = Arc::new(ErrorSource {
                error: *err_fn,
                bad_start: *bad_start,
            });
            let probe = src.probe(&req, lane.as_ref()).await.unwrap();
            let err = pool
                .start_from_source(format!("dr_e{idx}"), req.clone(), &probe, src, lane.clone())
                .await
                .unwrap_err();
            assert_eq!(err.code, *code);
            assert_eq!(pool.active_count(), 0);
        }

        // files.create failure releases reservation
        raw.fail_create.store(true, Ordering::SeqCst);
        let err = pool
            .start_from_opened(
                "dr_disk".into(),
                req.clone(),
                item_of(Some(16), None),
                true,
                Opened {
                    stream: Box::pin(EmptyStream),
                    start: 0,
                    size: Some(16),
                    validator: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(err.code, "disk.full");
        assert_eq!(pool.active_count(), 0);
        raw.fail_create.store(false, Ordering::SeqCst);

        // Zero-size source probe succeeds without calling ranged.open
        let zero_probe = Probe {
            items: vec![item_of(Some(0), None)],
            resumable: true,
        };
        let src: Arc<dyn Source> = Arc::new(ErrorSource {
            error: || SourceError::AuthRequired,
            bad_start: false,
        });
        assert_eq!(
            pool.start_from_source("dr_zero".into(), req.clone(), &zero_probe, src, lane)
                .await
                .unwrap(),
            StartOutcome::Started
        );
        // Duplicate draft id rejected
        let dup = pool
            .start_from_opened(
                "dr_zero".into(),
                req,
                item_of(Some(10), None),
                true,
                Opened {
                    stream: Box::pin(EmptyStream),
                    start: 0,
                    size: Some(10),
                    validator: None,
                },
            )
            .await
            .unwrap_err();
        assert_eq!(dup.code, "link.invalid");
        assert!(!pool.drop_draft("dr_absent").await);
        assert_eq!(
            pool.adopt("dr_absent", New::default()).await.unwrap_err(),
            ControlError::NotFound
        );
        pool.drop_all().await;
    }

    #[tokio::test(start_paused = true)]
    async fn chunk_straddling_cap_buffers_remainder_and_drop_releases_waiting_stream() {
        let (pool, _raw) = make_pool(PrefetchConfig {
            max_bytes: 10,
            checkpoint_bytes: 4,
            ..PrefetchConfig::default()
        });
        let chunks = vec![
            Ok(Bytes::new()),
            Ok(Bytes::from_static(b"01234567")),
            Ok(Bytes::from_static(b"89ABCD")),
            Ok(Bytes::from_static(b"EFGH")),
        ];
        pool.start_from_opened(
            "dr_cap_drop".into(),
            Request::default(),
            item_of(Some(20), None),
            true,
            Opened {
                stream: Box::pin(VecStream(chunks)),
                start: 0,
                size: Some(20),
                validator: None,
            },
        )
        .await
        .unwrap();
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        // Drop directly while waiting at the cap exercises StopSignal::Drop after wait_stop.
        assert!(pool.drop_draft("dr_cap_drop").await);
        assert_eq!(pool.active_count(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn write_and_sync_errors_do_not_claim_unsynced_bytes_and_preview_handles_oversize_unknown()
     {
        let (pool, raw) = make_pool(PrefetchConfig {
            checkpoint_bytes: 4,
            ..PrefetchConfig::default()
        });

        // Write failure -> done stays 0
        raw.fail_write.store(true, Ordering::SeqCst);
        pool.start_from_opened(
            "dr_wfail".into(),
            Request::default(),
            item_of(Some(16), Some("image/png")),
            true,
            Opened {
                stream: Box::pin(VecStream(vec![Ok(Bytes::from_static(b"12345678"))])),
                start: 0,
                size: Some(16),
                validator: None,
            },
        )
        .await
        .unwrap();
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            pool.preview_content("dr_wfail").await.unwrap_err().code,
            "probe.missing"
        );
        let p = pool.take("dr_wfail").await.unwrap();
        assert_eq!(p.pieces[0].done, 0);
        p.drop().await;
        raw.fail_write.store(false, Ordering::SeqCst);

        // Sync failure -> done stays 0
        raw.fail_sync.store(true, Ordering::SeqCst);
        pool.start_from_opened(
            "dr_sfail".into(),
            Request::default(),
            item_of(Some(16), None),
            true,
            Opened {
                stream: Box::pin(VecStream(vec![Ok(Bytes::from_static(b"12345678"))])),
                start: 0,
                size: Some(16),
                validator: None,
            },
        )
        .await
        .unwrap();
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        let p = pool.take("dr_sfail").await.unwrap();
        assert_eq!(p.pieces[0].done, 0);
        p.drop().await;
        raw.fail_sync.store(false, Ordering::SeqCst);

        // Unknown-size image exceeding 200 KB mid-stream -> probe.not_picture
        let big_chunk = Bytes::from(vec![7u8; (MAX_PREVIEW_BYTES as usize) + 10]);
        pool.start_from_opened(
            "dr_big_unknown".into(),
            Request::default(),
            item_of(None, Some("image/jpeg")),
            true,
            Opened {
                stream: Box::pin(VecStream(vec![Ok(big_chunk)])),
                start: 0,
                size: None,
                validator: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            pool.preview_content("dr_big_unknown")
                .await
                .unwrap_err()
                .code,
            "probe.not_picture"
        );
        pool.drop_all().await;
    }
}
