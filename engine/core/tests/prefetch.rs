//! Integration tests for prefetching while the add-link dialog is open (XDWL-145).

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::Stream;
use std::{
    collections::HashMap,
    future::Future,
    ops::Range,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::sync::{Notify, broadcast, watch};
use xd_core::{
    control::{ControlError, Desired, Events, Failure, New, Plan, Snapshot, State, Stop, Target},
    files::{FileHandle, Files, OnExisting, Place, Removal},
    hosts::{HostLimits, HostLimitsMemory},
    lane::{Endpoint, Lane, LaneError, Stream as Connection},
    prefetch::{
        Adopter, DRAFT_TTL, Handoff, MAX_ACTIVE_DRAFTS, MAX_PREFETCH_BYTES, MAX_PREVIEW_BYTES,
        PrefetchConfig, PrefetchPool, StartOutcome,
    },
    resume::Mark,
    source::{
        Fit, Item, Managed, ManagedSource, Opened, Probe, RangedSource, Request, Source,
        SourceError, Transfer,
    },
    supervisor::{Keep, Report, Supervisor, Work},
    transition::Signal,
    worker::{ConnectionPool, PoolConfig, PoolEnd},
};

const TWO_HUNDRED_MB: u64 = 200_000_000;
const FIVE_MB: u64 = 5_000_000;
const BLOCK_SIZE: usize = 256 * 1024;

/// Deterministic byte value for any file offset, cheap to compute and verify across 200 MB.
fn pattern_byte(offset: u64) -> u8 {
    let mixed = offset
        .wrapping_mul(31)
        .wrapping_add(offset >> 8)
        .wrapping_add(offset >> 16)
        .wrapping_add(17);
    (mixed & 0xff) as u8
}

/// Builds a deterministic slice for `range` using a fast page-stamped pattern.
fn pattern_chunk(range: Range<u64>) -> Bytes {
    let len = usize::try_from(range.end - range.start).expect("chunk fits in usize");
    let mut buf = vec![0u8; len];
    let mut at = range.start;
    let mut pos = 0;
    while pos < len {
        let page = at / 4096;
        let fill = pattern_byte(page);
        let in_page = usize::try_from(at % 4096).expect("offset in page");
        let take = (4096 - in_page).min(len - pos);
        buf[pos..pos + take].fill(fill);
        if in_page == 0 && take >= 8 {
            buf[pos..pos + 8].copy_from_slice(&page.to_le_bytes());
        }
        pos += take;
        at += take as u64;
    }
    Bytes::from(buf)
}

fn verify_pattern(data: &[u8]) {
    let mut offset = 0usize;
    while offset < data.len() {
        let page = (offset / 4096) as u64;
        let end = (offset + 4096).min(data.len());
        let slice = &data[offset..end];
        let fill = pattern_byte(page);
        let body_start = if slice.len() >= 8 {
            assert_eq!(
                &slice[..8],
                &page.to_le_bytes(),
                "page header mismatch at offset {offset}"
            );
            8
        } else {
            0
        };
        assert!(
            slice[body_start..].iter().all(|&b| b == fill),
            "page body mismatch at offset {offset}"
        );
        offset = end;
    }
}

#[derive(Default)]
struct FakeLane;

#[async_trait]
impl Lane for FakeLane {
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

type SharedBytes = Arc<Mutex<Vec<u8>>>;

#[derive(Clone, Default)]
struct MemFiles {
    entries: Arc<Mutex<HashMap<Place, SharedBytes>>>,
    removed: Arc<Mutex<Vec<Place>>>,
    fail_create: Arc<AtomicBool>,
}

impl MemFiles {
    fn exists(&self, place: &Place) -> bool {
        self.entries.lock().unwrap().contains_key(place)
    }

    fn bytes(&self, place: &Place) -> Option<Vec<u8>> {
        self.entries
            .lock()
            .unwrap()
            .get(place)
            .map(|buf| buf.lock().unwrap().clone())
    }

    fn len(&self, place: &Place) -> usize {
        self.entries
            .lock()
            .unwrap()
            .get(place)
            .map_or(0, |buf| buf.lock().unwrap().len())
    }

    fn count(&self) -> usize {
        self.entries.lock().unwrap().len()
    }

    fn seed(&self, place: Place, data: Vec<u8>) {
        self.entries
            .lock()
            .unwrap()
            .insert(place, Arc::new(Mutex::new(data)));
    }
}

struct MemHandle {
    data: Arc<Mutex<Vec<u8>>>,
}

#[async_trait]
impl FileHandle for MemHandle {
    async fn write_at(&self, offset: u64, data: Bytes) -> Result<(), Failure> {
        let start = usize::try_from(offset).map_err(|_| Failure::new("disk.failed"))?;
        let end = start
            .checked_add(data.len())
            .ok_or_else(|| Failure::new("disk.failed"))?;
        let mut buf = self.data.lock().unwrap();
        if buf.len() < end {
            buf.resize(end, 0);
        }
        buf[start..end].copy_from_slice(&data);
        Ok(())
    }

    async fn read_at(&self, offset: u64, len: u32) -> Result<Bytes, Failure> {
        let start = usize::try_from(offset).map_err(|_| Failure::new("disk.failed"))?;
        let want = usize::try_from(len).map_err(|_| Failure::new("disk.failed"))?;
        let buf = self.data.lock().unwrap();
        let end = start.saturating_add(want).min(buf.len());
        if start >= buf.len() {
            return Ok(Bytes::new());
        }
        Ok(Bytes::copy_from_slice(&buf[start..end]))
    }

    async fn sync(&self) -> Result<(), Failure> {
        Ok(())
    }
}

#[async_trait]
impl Files for MemFiles {
    async fn create(&self, at: &Place, size: Option<u64>) -> Result<Box<dyn FileHandle>, Failure> {
        if self.fail_create.load(Ordering::SeqCst) {
            return Err(Failure::new("disk.full"));
        }
        let initial = usize::try_from(size.unwrap_or(0)).unwrap_or(0);
        let data = Arc::new(Mutex::new(vec![0u8; initial]));
        self.entries
            .lock()
            .unwrap()
            .insert(at.clone(), Arc::clone(&data));
        Ok(Box::new(MemHandle { data }))
    }

    async fn open(&self, at: &Place) -> Result<Box<dyn FileHandle>, Failure> {
        let data = self
            .entries
            .lock()
            .unwrap()
            .get(at)
            .cloned()
            .ok_or_else(|| Failure::new("file.missing"))?;
        Ok(Box::new(MemHandle { data }))
    }

    async fn publish(&self, from: &Place, to: &Place, _rule: OnExisting) -> Result<Place, Failure> {
        let mut entries = self.entries.lock().unwrap();
        let data = entries
            .remove(from)
            .ok_or_else(|| Failure::new("file.missing"))?;
        entries.insert(to.clone(), data);
        Ok(to.clone())
    }

    async fn remove(&self, at: &Place, _how: Removal) -> Result<(), Failure> {
        let removed = self.entries.lock().unwrap().remove(at);
        if removed.is_none() {
            return Err(Failure::new("file.missing"));
        }
        self.removed.lock().unwrap().push(at.clone());
        Ok(())
    }

    async fn free(&self, _root: &str) -> Result<u64, Failure> {
        Ok(10 * 1024 * 1024 * 1024)
    }
}

struct PacedStream {
    at: u64,
    end: u64,
    chunk_size: u64,
    delay: Duration,
    sleep: Option<Pin<Box<tokio::time::Sleep>>>,
    dropped: Option<Arc<AtomicBool>>,
    fail_after: Option<u64>,
    sent: u64,
    active_counter: Option<Arc<AtomicUsize>>,
    max_active: Option<Arc<AtomicUsize>>,
}

impl PacedStream {
    fn new(range: Range<u64>, chunk_size: u64, delay: Duration) -> Self {
        Self {
            at: range.start,
            end: range.end,
            chunk_size: chunk_size.max(1),
            delay,
            sleep: None,
            dropped: None,
            fail_after: None,
            sent: 0,
            active_counter: None,
            max_active: None,
        }
    }

    fn with_drop_flag(mut self, flag: Arc<AtomicBool>) -> Self {
        self.dropped = Some(flag);
        self
    }

    fn with_fail_after(mut self, bytes: u64) -> Self {
        self.fail_after = Some(bytes);
        self
    }

    fn with_concurrency(mut self, active: Arc<AtomicUsize>, max: Arc<AtomicUsize>) -> Self {
        let now = active.fetch_add(1, Ordering::SeqCst) + 1;
        max.fetch_max(now, Ordering::SeqCst);
        self.active_counter = Some(active);
        self.max_active = Some(max);
        self
    }
}

impl Drop for PacedStream {
    fn drop(&mut self) {
        if let Some(flag) = &self.dropped {
            flag.store(true, Ordering::SeqCst);
        }
        if let Some(active) = &self.active_counter {
            active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Stream for PacedStream {
    type Item = Result<Bytes, SourceError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.at >= self.end {
            return Poll::Ready(None);
        }
        if let Some(limit) = self.fail_after
            && self.sent >= limit
        {
            self.fail_after = None;
            return Poll::Ready(Some(Err(SourceError::Transient {
                reason: xd_core::source::TransientReason::Interrupted,
                retry_after_secs: None,
            })));
        }
        if !self.delay.is_zero() {
            let delay = self.delay;
            let sleep = self
                .sleep
                .get_or_insert_with(|| Box::pin(tokio::time::sleep(delay)));
            if sleep.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            self.sleep = None;
        }
        let next_end = self.at.saturating_add(self.chunk_size).min(self.end);
        let chunk = pattern_chunk(self.at..next_end);
        self.sent = self.sent.saturating_add(next_end - self.at);
        self.at = next_end;
        Poll::Ready(Some(Ok(chunk)))
    }
}

struct FakeSource {
    size: u64,
    resumable: bool,
    content_type: Option<String>,
    first_delay: Duration,
    first_chunk: u64,
    follow_delay: Duration,
    ranges: Mutex<Vec<Range<u64>>>,
    active: Arc<AtomicUsize>,
    max_active: Arc<AtomicUsize>,
}

impl FakeSource {
    fn new(size: u64, first_chunk: u64, first_delay: Duration) -> Self {
        Self {
            size,
            resumable: true,
            content_type: Some("application/octet-stream".into()),
            first_delay,
            first_chunk,
            follow_delay: Duration::ZERO,
            ranges: Mutex::new(Vec::new()),
            active: Arc::new(AtomicUsize::new(0)),
            max_active: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn ranges(&self) -> Vec<Range<u64>> {
        self.ranges.lock().unwrap().clone()
    }

    fn max_active(&self) -> usize {
        self.max_active.load(Ordering::SeqCst)
    }

    fn item(&self) -> Item {
        Item {
            name: "big.bin".into(),
            size: Some(self.size),
            validator: None,
            modified: None,
            content_type: self.content_type.clone(),
            digests: Vec::new(),
            mirrors: Vec::new(),
        }
    }
}

#[async_trait]
impl Source for FakeSource {
    fn id(&self) -> &str {
        "fake.http"
    }

    fn fit(&self, _req: &Request) -> Fit {
        Fit::Generic
    }

    async fn probe(&self, _req: &Request, _lane: &dyn Lane) -> Result<Probe, SourceError> {
        Ok(Probe {
            items: vec![self.item()],
            resumable: self.resumable,
        })
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}

#[async_trait]
impl RangedSource for FakeSource {
    async fn open(
        &self,
        _req: &Request,
        _item: &Item,
        range: Range<u64>,
        _lane: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        let mut recorded = self.ranges.lock().unwrap();
        let is_first = recorded.is_empty();
        recorded.push(range.clone());
        drop(recorded);

        let (chunk, delay) = if is_first {
            (self.first_chunk, self.first_delay)
        } else {
            (BLOCK_SIZE as u64, self.follow_delay)
        };
        let stream = PacedStream::new(range.clone(), chunk, delay)
            .with_concurrency(Arc::clone(&self.active), Arc::clone(&self.max_active));
        Ok(Opened {
            stream: Box::pin(stream),
            start: range.start,
            size: Some(self.size),
            validator: None,
        })
    }
}

struct ManagedOnlySource;

#[async_trait]
impl Source for ManagedOnlySource {
    fn id(&self) -> &str {
        "fake.managed"
    }

    fn fit(&self, _req: &Request) -> Fit {
        Fit::Generic
    }

    async fn probe(&self, _req: &Request, _lane: &dyn Lane) -> Result<Probe, SourceError> {
        Ok(Probe {
            items: vec![Item {
                name: "stream.m3u8".into(),
                size: None,
                validator: None,
                modified: None,
                content_type: None,
                digests: Vec::new(),
                mirrors: Vec::new(),
            }],
            resumable: false,
        })
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Managed(self)
    }
}

#[async_trait]
impl ManagedSource for ManagedOnlySource {
    async fn run(
        &self,
        _req: &Request,
        _lanes: &dyn xd_core::lane::Lanes,
        _cx: Managed<'_>,
    ) -> Result<(), SourceError> {
        Ok(())
    }
}

struct NoopKeep;

#[async_trait]
impl Keep for NoopKeep {
    async fn save(
        &self,
        _download: &Snapshot,
        _mark: Option<&Mark>,
        _events: &[xd_core::control::Event],
    ) -> Result<(), Failure> {
        Ok(())
    }
}

struct RecordReportWork {
    probe: Probe,
    report: Mutex<Option<Report>>,
    ready: Notify,
}

impl RecordReportWork {
    fn new(probe: Probe) -> Self {
        Self {
            probe,
            report: Mutex::new(None),
            ready: Notify::new(),
        }
    }

    async fn wait_report(&self) -> Report {
        loop {
            if let Some(report) = self.report.lock().unwrap().clone() {
                return report;
            }
            self.ready.notified().await;
        }
    }
}

#[async_trait]
impl Work for RecordReportWork {
    async fn probe(&self, _download: &Snapshot) -> Result<Probe, Failure> {
        Ok(Probe {
            items: self.probe.items.clone(),
            resumable: self.probe.resumable,
        })
    }

    async fn load(
        &self,
        _download: &Snapshot,
        _probe: Probe,
        _mark: Option<Mark>,
        mut stop: Stop,
        report: Report,
    ) {
        *self.report.lock().unwrap() = Some(report.clone());
        self.ready.notify_waiters();
        stop.wait().await;
        report.signal(Signal::Drained).await;
    }

    async fn progress(&self, _download: &Snapshot) -> Option<(u64, Mark)> {
        None
    }

    async fn publish(&self, _download: &Snapshot) -> Result<(), Failure> {
        Ok(())
    }
}

async fn make_report(id: &str, request: Request, probe: Probe) -> (Supervisor, Report) {
    let (tx, _) = broadcast::channel(32);
    let work = Arc::new(RecordReportWork::new(probe));
    let supervisor = Supervisor::new(Arc::new(NoopKeep), work.clone(), Events(tx));
    let snapshot = Snapshot {
        id: id.into(),
        name: "big.bin".into(),
        target: Target::default(),
        request,
        desired: Desired::Running,
        state: State::Queued,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: 0,
        revision: 1,
    };
    supervisor.adopt(snapshot, None).await;
    let report = work.wait_report().await;
    (supervisor, report)
}

#[derive(Default)]
struct RecordingAdopter {
    handoffs: Mutex<Vec<(New, Handoff)>>,
    deny_code: Option<String>,
}

impl RecordingAdopter {
    fn denying(code: &str) -> Self {
        Self {
            handoffs: Mutex::new(Vec::new()),
            deny_code: Some(code.into()),
        }
    }

    fn take_handoff(&self) -> (New, Handoff) {
        self.handoffs.lock().unwrap().remove(0)
    }
}

#[async_trait]
impl Adopter for RecordingAdopter {
    async fn adopt(&self, new: New, handoff: Handoff) -> Result<String, ControlError> {
        if let Some(code) = &self.deny_code {
            return Err(ControlError::Denied { code: code.clone() });
        }
        let id = format!("dl_{}", handoff.draft);
        self.handoffs.lock().unwrap().push((new, handoff));
        Ok(id)
    }
}

fn sample_request(url: &str) -> Request {
    Request {
        link: url.into(),
        ..Request::default()
    }
}

fn sample_new(url: &str) -> New {
    New {
        request: sample_request(url),
        target: Target {
            root: "downloads".into(),
            folder: String::new(),
            name: Some("big.bin".into()),
        },
        desired: Desired::Running,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
    }
}

#[tokio::test(start_paused = true)]
async fn prefetch_ac1_keeps_first_bytes_of_200mb_file_and_completes_without_rerequest() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::default());
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter.clone());

    // 1 MB every 500 ms -> after 3 seconds of waiting, ~6 MB is prefetched.
    let source = Arc::new(FakeSource::new(
        TWO_HUNDRED_MB,
        1_000_000,
        Duration::from_millis(500),
    ));
    let lane: Arc<dyn Lane> = Arc::new(FakeLane);
    let req = sample_request("https://cdn.example/big.bin");
    let probe = source.probe(&req, lane.as_ref()).await.unwrap();

    let outcome = pool
        .start_from_source(
            "dr_ac1_200mb".into(),
            req.clone(),
            &probe,
            source.clone(),
            lane.clone(),
        )
        .await
        .unwrap();
    assert_eq!(outcome, StartOutcome::Started);

    // Simulate user looking at the dialog for 3 seconds (6 ticks of 500 ms = 6 MB loaded).
    for _ in 0..6 {
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(500)).await;
    }
    tokio::task::yield_now().await;

    let prefetch = pool.take("dr_ac1_200mb").await.expect("draft active");
    assert_eq!(prefetch.draft, "dr_ac1_200mb");
    let prefetched_bytes = prefetch.pieces.iter().map(|piece| piece.done).sum::<u64>();
    assert!(
        prefetched_bytes > 0 && prefetched_bytes <= MAX_PREFETCH_BYTES,
        "expected prefetched bytes in (0, 64 MiB], got {prefetched_bytes}"
    );

    let id = prefetch
        .adopt(sample_new("https://cdn.example/big.bin"))
        .await
        .unwrap();
    assert_eq!(id, "dl_dr_ac1_200mb");

    let (_new, handoff) = adopter.take_handoff();
    let place = handoff.place.clone();
    assert!(files.exists(&place));

    // Continue downloading the remaining bytes with the default 8-connection worker pool.
    let (supervisor, report) = make_report(&id, req, probe).await;
    let handle = files.open(&place).await.unwrap();
    let job = handoff.into_pool_job(
        source.clone(),
        lane,
        handle,
        report.attempt(),
        Some("cdn.example".into()),
        Some(Arc::new(HostLimitsMemory::default())),
    );
    let (_stop_tx, stop_rx) = watch::channel(false);
    let result = ConnectionPool::new(PoolConfig::default())
        .run(job, &report, Stop(stop_rx))
        .await
        .unwrap();
    assert_eq!(result.end, PoolEnd::Complete);
    supervisor.close().await;

    // The first request was the prefetch probe; every follow-up range from the pool must start at
    // or after `prefetched_bytes` so none of the prefetched prefix is requested again.
    let ranges = source.ranges();
    assert!(ranges.len() >= 2, "expected follow-up pool requests");
    for range in &ranges[1..] {
        assert!(
            range.start >= prefetched_bytes,
            "re-requested prefetched prefix: {range:?} < {prefetched_bytes}"
        );
    }

    let final_bytes = files.bytes(&place).expect("completed file present");
    assert_eq!(final_bytes.len() as u64, TWO_HUNDRED_MB);
    verify_pattern(&final_bytes);
}

#[tokio::test(start_paused = true)]
async fn prefetch_ac2_delete_removes_temp_file_within_one_second_and_expires_after_ten_minutes() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::default());
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter);

    // Part 1: 5 MB loaded, then DELETE /probes/{draft} -> file gone within 1 second.
    let place_del = pool.temp_place("dr_ac2_delete").unwrap();
    let stream_del = PacedStream::new(0..FIVE_MB, 500_000, Duration::ZERO);
    let outcome = pool
        .start_from_opened(
            "dr_ac2_delete".into(),
            sample_request("https://cdn.example/five.bin"),
            Item {
                name: "five.bin".into(),
                size: Some(FIVE_MB),
                validator: None,
                modified: None,
                content_type: Some("application/octet-stream".into()),
                digests: Vec::new(),
                mirrors: Vec::new(),
            },
            true,
            Opened {
                stream: Box::pin(stream_del),
                start: 0,
                size: Some(FIVE_MB),
                validator: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome, StartOutcome::Started);

    // Let background loader finish loading the 5 MB.
    tokio::time::advance(Duration::from_millis(50)).await;
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(files.exists(&place_del));
    assert_eq!(files.len(&place_del) as u64, FIVE_MB);

    let before = tokio::time::Instant::now();
    assert!(pool.drop_draft("dr_ac2_delete").await);
    assert!(before.elapsed() < Duration::from_secs(1));
    assert!(!files.exists(&place_del));
    assert_eq!(pool.active_count(), 0);

    // Part 2: 5 MB loaded, without DELETE -> still exists before 10 min, gone at 10 min.
    let place_exp = pool.temp_place("dr_ac2_expire").unwrap();
    let stream_exp = PacedStream::new(0..FIVE_MB, 500_000, Duration::ZERO);
    let outcome = pool
        .start_from_opened(
            "dr_ac2_expire".into(),
            sample_request("https://cdn.example/five2.bin"),
            Item {
                name: "five2.bin".into(),
                size: Some(FIVE_MB),
                validator: None,
                modified: None,
                content_type: Some("application/octet-stream".into()),
                digests: Vec::new(),
                mirrors: Vec::new(),
            },
            true,
            Opened {
                stream: Box::pin(stream_exp),
                start: 0,
                size: Some(FIVE_MB),
                validator: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome, StartOutcome::Started);

    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert!(files.exists(&place_exp));

    tokio::time::advance(DRAFT_TTL - Duration::from_secs(1)).await;
    tokio::task::yield_now().await;
    assert!(
        files.exists(&place_exp),
        "temp file must stay until 10 minutes elapse"
    );

    tokio::time::advance(Duration::from_secs(1)).await;
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    assert!(
        !files.exists(&place_exp),
        "temp file must be deleted after 10 minutes of test time"
    );
    assert_eq!(pool.active_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn prefetch_caps_at_64_mib_and_keeps_connection_waiting() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::default());
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter);

    let total = MAX_PREFETCH_BYTES + 4 * 1024 * 1024;
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let stream = PacedStream::new(0..total, 1024 * 1024, Duration::ZERO)
        .with_drop_flag(Arc::clone(&stream_dropped));
    let place = pool.temp_place("dr_cap").unwrap();

    pool.start_from_opened(
        "dr_cap".into(),
        sample_request("https://cdn.example/huge.bin"),
        Item {
            name: "huge.bin".into(),
            size: Some(total),
            validator: None,
            modified: None,
            content_type: Some("application/octet-stream".into()),
            digests: Vec::new(),
            mirrors: Vec::new(),
        },
        true,
        Opened {
            stream: Box::pin(stream),
            start: 0,
            size: Some(total),
            validator: None,
        },
    )
    .await
    .unwrap();

    // Advance enough time for all 64 MiB to load.
    tokio::time::advance(Duration::from_secs(5)).await;
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }

    // Stream must still be open and waiting at the 64 MiB cap.
    assert!(
        !stream_dropped.load(Ordering::SeqCst),
        "connection must wait instead of closing once 64 MiB is loaded"
    );

    let prefetch = pool.take("dr_cap").await.expect("draft active");
    assert_eq!(prefetch.pieces.len(), 1);
    assert_eq!(prefetch.pieces[0].done, MAX_PREFETCH_BYTES);
    assert_eq!(prefetch.pieces[0].end, total);

    prefetch.drop().await;
    assert!(
        stream_dropped.load(Ordering::SeqCst),
        "dropping the draft must close the waiting connection"
    );
    assert!(!files.exists(&place));
}

#[tokio::test(start_paused = true)]
async fn prefetch_limits_active_drafts_to_three_and_fourth_is_probe_only() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::default());
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter);

    assert_eq!(MAX_ACTIVE_DRAFTS, 3);
    for idx in 1..=3 {
        let draft = format!("dr_{idx}");
        let stream = PacedStream::new(0..1024, 256, Duration::from_secs(10));
        let outcome = pool
            .start_from_opened(
                draft,
                sample_request("https://cdn.example/item.bin"),
                Item {
                    name: "item.bin".into(),
                    size: Some(1024),
                    validator: None,
                    modified: None,
                    content_type: None,
                    digests: Vec::new(),
                    mirrors: Vec::new(),
                },
                true,
                Opened {
                    stream: Box::pin(stream),
                    start: 0,
                    size: Some(1024),
                    validator: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(outcome, StartOutcome::Started);
    }
    assert_eq!(pool.active_count(), 3);
    assert_eq!(files.count(), 3);

    // 4th draft is only probed: no temporary file is created and its stream is dropped.
    let fourth_dropped = Arc::new(AtomicBool::new(false));
    let fourth_stream = PacedStream::new(0..1024, 256, Duration::from_secs(10))
        .with_drop_flag(Arc::clone(&fourth_dropped));
    let fourth = pool
        .start_from_opened(
            "dr_4".into(),
            sample_request("https://cdn.example/fourth.bin"),
            Item {
                name: "fourth.bin".into(),
                size: Some(1024),
                validator: None,
                modified: None,
                content_type: None,
                digests: Vec::new(),
                mirrors: Vec::new(),
            },
            true,
            Opened {
                stream: Box::pin(fourth_stream),
                start: 0,
                size: Some(1024),
                validator: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(fourth, StartOutcome::ProbeOnly);
    assert!(fourth_dropped.load(Ordering::SeqCst));
    assert_eq!(pool.active_count(), 3);
    assert_eq!(files.count(), 3);

    // Dropping one frees a slot for a new draft.
    assert!(pool.drop_draft("dr_2").await);
    assert_eq!(pool.active_count(), 2);

    let fifth = pool
        .start_from_opened(
            "dr_5".into(),
            sample_request("https://cdn.example/fifth.bin"),
            Item {
                name: "fifth.bin".into(),
                size: Some(1024),
                validator: None,
                modified: None,
                content_type: None,
                digests: Vec::new(),
                mirrors: Vec::new(),
            },
            true,
            Opened {
                stream: Box::pin(PacedStream::new(0..1024, 256, Duration::ZERO)),
                start: 0,
                size: Some(1024),
                validator: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(fifth, StartOutcome::Started);
    assert_eq!(pool.active_count(), 3);

    pool.drop_all().await;
    assert_eq!(pool.active_count(), 0);
    assert_eq!(files.count(), 0);
}

#[tokio::test(start_paused = true)]
async fn prefetch_cleanup_on_start_removes_leftover_temp_files() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::default());
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter);

    let stale_a = pool.temp_place("dr_old_a").unwrap();
    let stale_b = pool.temp_place("dr_old_b").unwrap();
    let missing = pool.temp_place("dr_missing").unwrap();
    files.seed(stale_a.clone(), vec![1, 2, 3]);
    files.seed(stale_b.clone(), vec![4, 5, 6]);

    assert!(pool.is_prefetch_path(&stale_a.path));
    assert!(!pool.is_prefetch_path("other/file.bin"));

    let removed = pool
        .cleanup_on_start([stale_a.clone(), stale_b.clone(), missing])
        .await;
    assert_eq!(removed, 2);
    assert!(!files.exists(&stale_a));
    assert!(!files.exists(&stale_b));
}

#[tokio::test(start_paused = true)]
async fn prefetch_denied_adopt_and_expired_adopt_clean_up_temp_file() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::denying("gate.denied"));
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter);

    let place = pool.temp_place("dr_denied").unwrap();
    pool.start_from_opened(
        "dr_denied".into(),
        sample_request("https://cdn.example/denied.bin"),
        Item {
            name: "denied.bin".into(),
            size: Some(4096),
            validator: None,
            modified: None,
            content_type: None,
            digests: Vec::new(),
            mirrors: Vec::new(),
        },
        true,
        Opened {
            stream: Box::pin(PacedStream::new(0..4096, 4096, Duration::ZERO)),
            start: 0,
            size: Some(4096),
            validator: None,
        },
    )
    .await
    .unwrap();

    let err = pool
        .adopt("dr_denied", sample_new("https://cdn.example/denied.bin"))
        .await
        .unwrap_err();
    assert_eq!(
        err,
        ControlError::Denied {
            code: "gate.denied".into()
        }
    );
    assert!(!files.exists(&place));

    // Also test adopting an already-taken Prefetch after its expires instant.
    let files2 = Arc::new(MemFiles::default());
    let adopter2 = Arc::new(RecordingAdopter::default());
    let pool2 = PrefetchPool::new(PrefetchConfig::default(), files2.clone(), adopter2);
    let place2 = pool2.temp_place("dr_late").unwrap();
    pool2
        .start_from_opened(
            "dr_late".into(),
            sample_request("https://cdn.example/late.bin"),
            Item {
                name: "late.bin".into(),
                size: Some(4096),
                validator: None,
                modified: None,
                content_type: None,
                digests: Vec::new(),
                mirrors: Vec::new(),
            },
            true,
            Opened {
                stream: Box::pin(PacedStream::new(0..4096, 4096, Duration::ZERO)),
                start: 0,
                size: Some(4096),
                validator: None,
            },
        )
        .await
        .unwrap();

    let prefetch = pool2.take("dr_late").await.unwrap();
    tokio::time::advance(DRAFT_TTL + Duration::from_secs(1)).await;
    let err = prefetch
        .adopt(sample_new("https://cdn.example/late.bin"))
        .await
        .unwrap_err();
    assert_eq!(err, ControlError::NotFound);
    assert!(!files2.exists(&place2));
}

#[tokio::test(start_paused = true)]
async fn prefetch_preview_content_returns_small_pictures_and_rejects_others() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::default());
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter);

    // Missing draft -> probe.missing
    let missing = pool.preview_content("dr_nope").await.unwrap_err();
    assert_eq!(missing.code, "probe.missing");

    // Small picture (<= 200 KB) -> returns exact bytes
    let small_size = 8_192u64;
    pool.start_from_opened(
        "dr_img".into(),
        sample_request("https://cdn.example/thumb.png"),
        Item {
            name: "thumb.png".into(),
            size: Some(small_size),
            validator: None,
            modified: None,
            content_type: Some("image/png".into()),
            digests: Vec::new(),
            mirrors: Vec::new(),
        },
        true,
        Opened {
            stream: Box::pin(PacedStream::new(0..small_size, 4096, Duration::ZERO)),
            start: 0,
            size: Some(small_size),
            validator: None,
        },
    )
    .await
    .unwrap();
    let bytes = pool.preview_content("dr_img").await.unwrap();
    assert_eq!(bytes.len() as u64, small_size);
    verify_pattern(&bytes);

    // Oversized picture (> 200 KB) -> probe.not_picture
    let big_img = MAX_PREVIEW_BYTES + 1;
    pool.start_from_opened(
        "dr_big_img".into(),
        sample_request("https://cdn.example/wall.png"),
        Item {
            name: "wall.png".into(),
            size: Some(big_img),
            validator: None,
            modified: None,
            content_type: Some("image/png".into()),
            digests: Vec::new(),
            mirrors: Vec::new(),
        },
        true,
        Opened {
            stream: Box::pin(PacedStream::new(0..big_img, 65_536, Duration::ZERO)),
            start: 0,
            size: Some(big_img),
            validator: None,
        },
    )
    .await
    .unwrap();
    let err = pool.preview_content("dr_big_img").await.unwrap_err();
    assert_eq!(err.code, "probe.not_picture");

    // Non-image content -> probe.not_picture
    pool.start_from_opened(
        "dr_bin".into(),
        sample_request("https://cdn.example/app.zip"),
        Item {
            name: "app.zip".into(),
            size: Some(4096),
            validator: None,
            modified: None,
            content_type: Some("application/zip".into()),
            digests: Vec::new(),
            mirrors: Vec::new(),
        },
        true,
        Opened {
            stream: Box::pin(PacedStream::new(0..4096, 4096, Duration::ZERO)),
            start: 0,
            size: Some(4096),
            validator: None,
        },
    )
    .await
    .unwrap();
    let err = pool.preview_content("dr_bin").await.unwrap_err();
    assert_eq!(err.code, "probe.not_picture");

    pool.drop_all().await;
}

#[tokio::test(start_paused = true)]
async fn prefetch_respects_host_limits_when_continuing_in_worker_pool() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::default());
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter.clone());

    let total = 8 * 1024 * 1024u64;
    let mut source_inner = FakeSource::new(total, 512 * 1024, Duration::from_millis(200));
    source_inner.follow_delay = Duration::from_millis(5);
    let source = Arc::new(source_inner);
    let lane: Arc<dyn Lane> = Arc::new(FakeLane);
    let req = sample_request("https://limited.example/data.bin");
    let probe = source.probe(&req, lane.as_ref()).await.unwrap();

    pool.start_from_source(
        "dr_host".into(),
        req.clone(),
        &probe,
        source.clone(),
        lane.clone(),
    )
    .await
    .unwrap();

    for _ in 0..3 {
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(200)).await;
    }
    tokio::task::yield_now().await;

    let prefetch = pool.take("dr_host").await.unwrap();
    let prefetched = prefetch.pieces[0].done;
    assert!(prefetched > 0);
    let id = prefetch
        .adopt(sample_new("https://limited.example/data.bin"))
        .await
        .unwrap();
    let (_new, handoff) = adopter.take_handoff();
    let place = handoff.place.clone();

    let limits = Arc::new(HostLimitsMemory::default());
    limits.learn("limited.example", 3).await; // learned limit = 2

    let (supervisor, report) = make_report(&id, req, probe).await;
    let handle = files.open(&place).await.unwrap();
    let job = handoff.into_pool_job(
        source.clone(),
        lane,
        handle,
        report.attempt(),
        Some("limited.example".into()),
        Some(limits),
    );
    let (_stop_tx, stop_rx) = watch::channel(false);
    let config = PoolConfig {
        range_request_size: 256 * 1024,
        ..PoolConfig::default()
    };
    let result = ConnectionPool::new(config)
        .run(job, &report, Stop(stop_rx))
        .await
        .unwrap();
    assert_eq!(result.end, PoolEnd::Complete);
    supervisor.close().await;

    assert!(
        source.max_active() <= 2,
        "pool exceeded host limit of 2: {}",
        source.max_active()
    );
    for range in &source.ranges()[1..] {
        assert!(range.start >= prefetched);
    }
    let data = files.bytes(&place).unwrap();
    assert_eq!(data.len() as u64, total);
    verify_pattern(&data);
}

#[tokio::test(start_paused = true)]
async fn prefetch_edge_cases_unknown_size_stream_error_managed_source_and_validation() {
    let files = Arc::new(MemFiles::default());
    let adopter = Arc::new(RecordingAdopter::default());
    let pool = PrefetchPool::new(PrefetchConfig::default(), files.clone(), adopter);

    // Invalid draft id
    assert_eq!(
        pool.temp_place("../escape").unwrap_err().code,
        "disk.outside"
    );
    assert_eq!(pool.temp_place("").unwrap_err().code, "disk.outside");

    // Managed source -> ProbeOnly
    let managed: Arc<dyn Source> = Arc::new(ManagedOnlySource);
    let lane: Arc<dyn Lane> = Arc::new(FakeLane);
    let req = sample_request("https://cdn.example/live.m3u8");
    let probe = managed.probe(&req, lane.as_ref()).await.unwrap();
    assert_eq!(
        pool.start_from_source("dr_managed".into(), req, &probe, managed, lane)
            .await
            .unwrap(),
        StartOutcome::ProbeOnly
    );

    // Non-zero stream start -> source.no_ranges and no leaked slot/file
    let bad_start = pool
        .start_from_opened(
            "dr_bad_start".into(),
            sample_request("https://cdn.example/offset.bin"),
            Item {
                name: "offset.bin".into(),
                size: Some(1024),
                validator: None,
                modified: None,
                content_type: None,
                digests: Vec::new(),
                mirrors: Vec::new(),
            },
            true,
            Opened {
                stream: Box::pin(PacedStream::new(10..1024, 512, Duration::ZERO)),
                start: 10,
                size: Some(1024),
                validator: None,
            },
        )
        .await
        .unwrap_err();
    assert_eq!(bad_start.code, "source.no_ranges");
    assert_eq!(pool.active_count(), 0);
    assert_eq!(files.count(), 0);

    // Unknown size stream that finishes cleanly sets exact piece end on EOF
    pool.start_from_opened(
        "dr_unknown".into(),
        sample_request("https://cdn.example/unknown.bin"),
        Item {
            name: "unknown.bin".into(),
            size: None,
            validator: None,
            modified: None,
            content_type: None,
            digests: Vec::new(),
            mirrors: Vec::new(),
        },
        true,
        Opened {
            stream: Box::pin(PacedStream::new(0..3000, 1000, Duration::ZERO)),
            start: 0,
            size: None,
            validator: None,
        },
    )
    .await
    .unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    let prefetch = pool.take("dr_unknown").await.unwrap();
    assert_eq!(prefetch.pieces.len(), 1);
    assert_eq!(prefetch.pieces[0].start, 0);
    assert_eq!(prefetch.pieces[0].end, 3000);
    assert_eq!(prefetch.pieces[0].done, 3000);
    prefetch.drop().await;

    // Stream error mid-transfer preserves bytes synced before the error
    let failing = PacedStream::new(0..10_000, 2_000, Duration::ZERO).with_fail_after(4_000);
    pool.start_from_opened(
        "dr_err".into(),
        sample_request("https://cdn.example/err.bin"),
        Item {
            name: "err.bin".into(),
            size: Some(10_000),
            validator: None,
            modified: None,
            content_type: None,
            digests: Vec::new(),
            mirrors: Vec::new(),
        },
        true,
        Opened {
            stream: Box::pin(failing),
            start: 0,
            size: Some(10_000),
            validator: None,
        },
    )
    .await
    .unwrap();
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    let prefetch = pool.take("dr_err").await.unwrap();
    assert_eq!(prefetch.pieces[0].done, 4_000);
    prefetch.drop().await;
}
