//! Integration coverage for the live ranged worker pool.

use async_trait::async_trait;
use bytes::Bytes;
use futures_core::Stream;
use std::{
    future::Future,
    ops::Range,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
    time::Duration,
};
use tokio::sync::{Mutex as AsyncMutex, Notify, broadcast};
use xd_core::{
    control::{Desired, Event, Events, Failure, Plan, Snapshot, State, Stop, Target},
    files::FileHandle,
    hosts::{HostLimits, HostLimitsMemory},
    lane::{Endpoint, Lane, LaneError, Stream as Connection},
    planner::RacePolicy,
    resume::{Mark, SavedPiece},
    source::{
        ByteStream, Fit, Item, Opened, Probe, RangedSource, Request, Source, SourceError, Transfer,
    },
    supervisor::{Keep, Report, Supervisor, Work},
    transition::Signal,
    worker::{ConnectionPool, DEFAULT_CONNECTIONS_PER_FILE, PoolConfig, PoolEnd, PoolJob},
    writer::Writer,
};

const SIZE: u64 = 8 * 1024 * 1024;
const RANGE_SIZE: u64 = 64 * 1024;
const PIECE_COUNT: u64 = 8;

#[derive(Default)]
struct ProbeLane;

#[async_trait]
impl Lane for ProbeLane {
    fn id(&self) -> &str {
        "test"
    }
    async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
        Ok(None)
    }
    async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Connection>, LaneError> {
        Err(LaneError::Refused)
    }
}

struct StateOfServer {
    active: AtomicUsize,
    sent: AtomicU64,
    requested: Mutex<Vec<Range<u64>>>,
    resumed: std::sync::atomic::AtomicBool,
    resume: Arc<Notify>,
    opened: Arc<Notify>,
}

impl Default for StateOfServer {
    fn default() -> Self {
        Self {
            active: AtomicUsize::new(0),
            sent: AtomicU64::new(0),
            requested: Mutex::default(),
            resumed: std::sync::atomic::AtomicBool::new(false),
            resume: Arc::new(Notify::new()),
            opened: Arc::new(Notify::new()),
        }
    }
}

struct SlowStream {
    at: u64,
    end: u64,
    state: Arc<StateOfServer>,
    delay: Pin<Box<tokio::time::Sleep>>,
    resume: Pin<Box<dyn Future<Output = ()> + Send>>,
    closed: bool,
}

impl SlowStream {
    fn finish(&mut self) {
        if !self.closed {
            self.closed = true;
            self.state.active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

impl Stream for SlowStream {
    type Item = Result<Bytes, SourceError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.at >= self.end {
            self.finish();
            return Poll::Ready(None);
        }
        if self.delay.as_mut().poll(cx).is_pending() {
            return Poll::Pending;
        }
        let max_count = (self.end - self.at).min(RANGE_SIZE);
        let mut count = self.state.reserve(max_count);
        if count == 0 {
            if self.resume.as_mut().poll(cx).is_pending() {
                return Poll::Pending;
            }
            count = self.state.reserve(max_count);
        }
        self.at += count;
        self.delay = Box::pin(tokio::time::sleep(Duration::from_millis(10)));
        Poll::Ready(Some(Ok(Bytes::from(vec![7; count as usize]))))
    }
}

impl StateOfServer {
    fn reserve(&self, max_count: u64) -> u64 {
        loop {
            if self.resumed.load(Ordering::SeqCst) {
                self.sent.fetch_add(max_count, Ordering::SeqCst);
                return max_count;
            }
            let sent = self.sent.load(Ordering::SeqCst);
            if sent >= SIZE / 2 {
                return 0;
            }
            let count = max_count.min(SIZE / 2 - sent);
            if self
                .sent
                .compare_exchange(sent, sent + count, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                return count;
            }
        }
    }
}

impl Drop for SlowStream {
    fn drop(&mut self) {
        self.finish();
    }
}

struct RangeServer(Arc<StateOfServer>);

fn pool_probe() -> Probe {
    Probe {
        items: vec![item()],
        resumable: true,
    }
}

#[async_trait]
impl Source for RangeServer {
    fn id(&self) -> &str {
        "test"
    }
    fn fit(&self, _: &Request) -> Fit {
        Fit::Exact
    }
    async fn probe(&self, _: &Request, _: &dyn Lane) -> Result<Probe, SourceError> {
        Ok(pool_probe())
    }
    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}

#[async_trait]
impl RangedSource for RangeServer {
    async fn open(
        &self,
        _: &Request,
        _: &Item,
        range: Range<u64>,
        _: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        self.0.requested.lock().unwrap().push(range.clone());
        self.0.active.fetch_add(1, Ordering::SeqCst);
        self.0.opened.notify_one();
        let stream: ByteStream = Box::pin(SlowStream {
            at: range.start,
            end: range.end,
            state: self.0.clone(),
            delay: Box::pin(tokio::time::sleep(Duration::from_millis(10))),
            resume: Box::pin(self.0.resume.clone().notified_owned()),
            closed: false,
        });
        Ok(Opened {
            stream,
            start: range.start,
            size: Some(SIZE),
            validator: None,
        })
    }
}

fn item() -> Item {
    Item {
        name: "file.bin".into(),
        size: Some(SIZE),
        validator: None,
        modified: None,
        content_type: None,
        digests: vec![],
        mirrors: vec![],
    }
}

#[derive(Clone)]
struct MemoryFile {
    data: Arc<Mutex<Vec<u8>>>,
    coverage: Arc<Mutex<Vec<bool>>>,
    written: Arc<AtomicU64>,
}

impl MemoryFile {
    fn new() -> Self {
        Self {
            data: Arc::new(Mutex::new(vec![0; SIZE as usize])),
            coverage: Arc::new(Mutex::new(vec![false; SIZE as usize])),
            written: Arc::new(AtomicU64::new(0)),
        }
    }
}

#[async_trait]
impl FileHandle for MemoryFile {
    async fn write_at(&self, offset: u64, data: Bytes) -> Result<(), Failure> {
        let start = usize::try_from(offset).map_err(|_| Failure::new("disk.io"))?;
        let end = start
            .checked_add(data.len())
            .ok_or_else(|| Failure::new("disk.io"))?;
        let mut file = self.data.lock().unwrap();
        file.get_mut(start..end)
            .ok_or_else(|| Failure::new("disk.io"))?
            .copy_from_slice(&data);
        let mut coverage = self.coverage.lock().unwrap();
        let mut new_bytes = 0_u64;
        for seen in &mut coverage[start..end] {
            if !*seen {
                *seen = true;
                new_bytes += 1;
            }
        }
        self.written.fetch_add(new_bytes, Ordering::SeqCst);
        Ok(())
    }
    async fn read_at(&self, offset: u64, len: u32) -> Result<Bytes, Failure> {
        let start = usize::try_from(offset).map_err(|_| Failure::new("disk.io"))?;
        let end = start
            .checked_add(len as usize)
            .ok_or_else(|| Failure::new("disk.io"))?;
        let file = self.data.lock().unwrap();
        Ok(Bytes::copy_from_slice(
            file.get(start..end)
                .ok_or_else(|| Failure::new("disk.io"))?,
        ))
    }
    async fn sync(&self) -> Result<(), Failure> {
        Ok(())
    }
}

struct PoolWork {
    source: Arc<dyn Source>,
    config: PoolConfig,
    host: Option<HostContext>,
    writer: Mutex<Option<Arc<AsyncMutex<Writer>>>>,
    file: Mutex<Option<MemoryFile>>,
}

#[derive(Clone)]
struct HostContext {
    host: Option<String>,
    limits: Arc<dyn HostLimits>,
    user_rule: Option<u16>,
}

#[async_trait]
impl Work for PoolWork {
    async fn probe(&self, _: &Snapshot) -> Result<Probe, Failure> {
        Ok(Probe {
            items: vec![item()],
            resumable: true,
        })
    }
    async fn load(
        &self,
        download: &Snapshot,
        _: Probe,
        _: Option<Mark>,
        stop: Stop,
        report: Report,
    ) {
        let file = MemoryFile::new();
        *self.file.lock().unwrap() = Some(file.clone());
        let pieces = (0..PIECE_COUNT)
            .map(|index| SavedPiece {
                start: index * SIZE / PIECE_COUNT,
                end: (index + 1) * SIZE / PIECE_COUNT,
                done: 0,
            })
            .collect::<Vec<_>>();
        let writer = Arc::new(AsyncMutex::new(Writer::new(
            Box::new(file),
            report.attempt(),
            pieces.clone(),
        )));
        *self.writer.lock().unwrap() = Some(writer.clone());
        let result = ConnectionPool::new(PoolConfig {
            default_connections: 8,
            min_split: RANGE_SIZE,
            range_request_size: RANGE_SIZE,
            race_policy: RacePolicy {
                minimum_time_remaining: Duration::from_secs(u64::MAX),
                free_time_factor: u64::MAX,
            },
            ..self.config
        })
        .run(
            PoolJob {
                source: self.source.clone(),
                request: download.request.clone(),
                item: item(),
                lane: Arc::new(ProbeLane),
                writer,
                pieces,
                resumable: true,
                progress: None,
                host: self.host.as_ref().and_then(|context| context.host.clone()),
                host_limits: self
                    .host
                    .as_ref()
                    .map(|context| Arc::clone(&context.limits)),
                user_rule: self.host.as_ref().and_then(|context| context.user_rule),
            },
            &report,
            stop,
        )
        .await;
        report.signal(Signal::Checkpoint).await;
        report
            .signal(match result {
                Ok(result) if result.end == PoolEnd::Complete => Signal::Finished,
                Ok(_) => Signal::Drained,
                Err(error) => Signal::Failed(source_failure(error)),
            })
            .await;
    }
    async fn progress(&self, _: &Snapshot) -> Option<(u64, Mark)> {
        let file = self.file.lock().unwrap().clone()?;
        let done = file.written.load(Ordering::SeqCst).min(SIZE);
        let pieces = vec![SavedPiece {
            start: 0,
            end: SIZE,
            done,
        }];
        let writer = self.writer.lock().unwrap().clone()?;
        writer.lock().await.checkpoint().await.ok()?;
        Some((
            done,
            Mark {
                version: 1,
                validator: None,
                size: Some(SIZE),
                modified: None,
                pieces,
            },
        ))
    }
    async fn publish(&self, _: &Snapshot) -> Result<(), Failure> {
        Ok(())
    }
}

fn source_failure(error: SourceError) -> Failure {
    match error {
        SourceError::Permanent(failure) => failure,
        _ => Failure::new("source.interrupted"),
    }
}

struct MemoryKeep;

#[async_trait]
impl Keep for MemoryKeep {
    async fn save(&self, _: &Snapshot, _: Option<&Mark>, _: &[Event]) -> Result<(), Failure> {
        Ok(())
    }
}

struct ProgressKeep(Arc<AtomicU64>);

#[async_trait]
impl Keep for ProgressKeep {
    async fn save(
        &self,
        download: &Snapshot,
        _: Option<&Mark>,
        _: &[Event],
    ) -> Result<(), Failure> {
        self.0.store(download.done, Ordering::SeqCst);
        Ok(())
    }
}

fn snapshot(connections: Option<u16>) -> Snapshot {
    Snapshot {
        id: "dl_test".into(),
        name: "file.bin".into(),
        target: Target::default(),
        request: Request {
            link: "test://file".into(),
            ..Request::default()
        },
        desired: Desired::Running,
        state: State::Queued,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan {
            connections,
            ..Plan::default()
        },
        failure: None,
        added_at: 0,
        revision: 1,
    }
}

fn test_pool_config() -> PoolConfig {
    PoolConfig {
        default_connections: 8,
        min_split: RANGE_SIZE,
        range_request_size: RANGE_SIZE,
        race_policy: RacePolicy {
            minimum_time_remaining: Duration::from_secs(u64::MAX),
            free_time_factor: u64::MAX,
        },
        ..PoolConfig::default()
    }
}

async fn start_range_pool(
    config: PoolConfig,
    connections: Option<u16>,
) -> (Arc<StateOfServer>, Supervisor) {
    let state = Arc::new(StateOfServer::default());
    let work = Arc::new(PoolWork {
        source: Arc::new(RangeServer(state.clone())),
        config,
        host: None,
        writer: Mutex::default(),
        file: Mutex::default(),
    });
    let supervisor = Supervisor::new(Arc::new(MemoryKeep), work, Events(broadcast::channel(16).0));
    supervisor.adopt(snapshot(connections), None).await;
    (state, supervisor)
}

async fn start_host_range_pool(
    limits: Arc<dyn HostLimits>,
    user_rule: Option<u16>,
) -> (Arc<StateOfServer>, Supervisor) {
    let state = Arc::new(StateOfServer::default());
    let work = Arc::new(PoolWork {
        source: Arc::new(RangeServer(state.clone())),
        config: PoolConfig {
            auto_start_connections: 16,
            max_connections: 32,
            step_interval: Duration::from_secs(3600),
            ..test_pool_config()
        },
        host: Some(HostContext {
            host: Some("a.com".into()),
            limits,
            user_rule,
        }),
        writer: Mutex::default(),
        file: Mutex::default(),
    });
    let supervisor = Supervisor::new(Arc::new(MemoryKeep), work, Events(broadcast::channel(16).0));
    supervisor.adopt(snapshot(None), None).await;
    (state, supervisor)
}

async fn start_refusing_pool(
    source: Arc<dyn Source>,
    limits: Arc<dyn HostLimits>,
    host: Option<&str>,
    user_rule: Option<u16>,
    config: PoolConfig,
) -> Supervisor {
    let work = Arc::new(PoolWork {
        source,
        config,
        host: Some(HostContext {
            host: host.map(str::to_owned),
            limits,
            user_rule,
        }),
        writer: Mutex::default(),
        file: Mutex::default(),
    });
    let supervisor = Supervisor::new(Arc::new(MemoryKeep), work, Events(broadcast::channel(16).0));
    supervisor.adopt(snapshot(None), None).await;
    supervisor
}

#[tokio::test]
async fn a_refusal_limit_caps_the_next_download_at_eight_ac1() {
    let limits = Arc::new(HostLimitsMemory::default());
    limits.learn("a.com", 9).await;
    let (state, supervisor) = start_host_range_pool(limits, None).await;
    wait_for_active(&state, 8).await;
    assert_eq!(state.active.load(Ordering::SeqCst), 8);
    supervisor.close().await;
}

#[tokio::test]
async fn a_per_host_user_rule_wins_over_the_learned_limit_ac2() {
    let limits = Arc::new(HostLimitsMemory::default());
    limits.learn("a.com", 9).await;

    let (four_state, four_supervisor) = start_host_range_pool(limits.clone(), Some(4)).await;
    wait_for_active(&four_state, 4).await;
    assert_eq!(four_state.active.load(Ordering::SeqCst), 4);
    four_supervisor.close().await;

    let (twelve_state, twelve_supervisor) = start_host_range_pool(limits, Some(12)).await;
    wait_for_active(&twelve_state, 12).await;
    assert_eq!(twelve_state.active.load(Ordering::SeqCst), 12);
    twelve_supervisor.close().await;
}

#[tokio::test]
async fn an_automatic_refusal_is_learned_for_its_host() {
    let limits = Arc::new(HostLimitsMemory::default());
    let source = Arc::new(RefusedOnceSource::new());
    let supervisor = start_refusing_pool(
        source.clone(),
        limits.clone(),
        Some("a.com"),
        None,
        test_pool_config(),
    )
    .await;
    source.wait_for_calls(8).await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while limits.get("a.com").await != Some(7) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the automatic refusal should be remembered");
    assert_eq!(limits.get("a.com").await, Some(7));
    supervisor.close().await;
}

#[tokio::test]
async fn a_cut_connection_does_not_store_a_host_limit_ac1() {
    let limits = Arc::new(HostLimitsMemory::default());
    let supervisor = start_refusing_pool(
        Arc::new(CutConnectionSource),
        limits.clone(),
        Some("a.com"),
        None,
        test_pool_config(),
    )
    .await;

    wait_for_state(&supervisor, State::Failed).await;
    assert_eq!(limits.get("a.com").await, None);
    supervisor.close().await;
}

#[tokio::test]
async fn a_503_busy_response_remembers_the_current_host_limit_ac2() {
    let limits = Arc::new(HostLimitsMemory::default());
    let source = Arc::new(RefusedOnceSource::transient_once());
    let supervisor = start_refusing_pool(
        source.clone(),
        limits.clone(),
        Some("a.com"),
        None,
        test_pool_config(),
    )
    .await;
    wait_for_state(&supervisor, State::Failed).await;
    assert_eq!(limits.get("a.com").await, Some(7));
    supervisor.close().await;
}

#[tokio::test]
async fn a_refusal_without_a_host_does_not_learn_a_limit() {
    let limits = Arc::new(HostLimitsMemory::default());
    let source = Arc::new(RefusedOnceSource::new());
    let supervisor = start_refusing_pool(
        source.clone(),
        limits.clone(),
        None,
        None,
        test_pool_config(),
    )
    .await;
    source.wait_for_calls(8).await;
    while source.accepted.load(Ordering::SeqCst) < 7 {
        tokio::task::yield_now().await;
    }
    assert_eq!(limits.get("a.com").await, None);
    supervisor.close().await;
}

#[tokio::test]
async fn a_user_rule_refusal_does_not_change_the_learned_limit() {
    let limits = Arc::new(HostLimitsMemory::default());
    let source = Arc::new(RefusedOnceSource::new());
    let supervisor = start_refusing_pool(
        source,
        limits.clone(),
        Some("a.com"),
        Some(4),
        test_pool_config(),
    )
    .await;
    wait_for_state(&supervisor, State::Failed).await;
    assert_eq!(limits.get("a.com").await, None);
    supervisor.close().await;
}

async fn wait_for_active(state: &StateOfServer, expected: usize) {
    loop {
        let opened = state.opened.notified();
        tokio::pin!(opened);
        opened.as_mut().enable();
        if state.active.load(Ordering::SeqCst) == expected {
            return;
        }
        opened.await;
    }
}

async fn wait_for_state(supervisor: &Supervisor, expected: State) {
    while supervisor.state("dl_test").await != Some(expected) {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
}

struct PendingStream;

impl Stream for PendingStream {
    type Item = Result<Bytes, SourceError>;

    fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Pending
    }
}

struct EndedStream;

impl Stream for EndedStream {
    type Item = Result<Bytes, SourceError>;

    fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        Poll::Ready(None)
    }
}

struct CutConnectionSource;

#[async_trait]
impl Source for CutConnectionSource {
    fn id(&self) -> &str {
        "cut-connection-test"
    }

    fn fit(&self, _: &Request) -> Fit {
        Fit::Exact
    }

    async fn probe(&self, _: &Request, _: &dyn Lane) -> Result<Probe, SourceError> {
        Ok(pool_probe())
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}

#[async_trait]
impl RangedSource for CutConnectionSource {
    async fn open(
        &self,
        _: &Request,
        _: &Item,
        range: Range<u64>,
        _: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        Ok(Opened {
            stream: Box::pin(EndedStream),
            start: range.start,
            size: Some(SIZE),
            validator: None,
        })
    }
}

struct RefusedOnceSource {
    calls: AtomicUsize,
    accepted: AtomicUsize,
    opened: Notify,
    always_refuse: bool,
    failure_code: &'static str,
    transient_once: bool,
}

impl RefusedOnceSource {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            accepted: AtomicUsize::new(0),
            opened: Notify::new(),
            always_refuse: false,
            failure_code: "source.refused",
            transient_once: false,
        }
    }

    fn always_refuse() -> Self {
        Self {
            always_refuse: true,
            ..Self::new()
        }
    }

    fn transient_once() -> Self {
        Self {
            transient_once: true,
            ..Self::new()
        }
    }

    fn always_fail_with(code: &'static str) -> Self {
        Self {
            always_refuse: true,
            failure_code: code,
            ..Self::new()
        }
    }

    async fn wait_for_calls(&self, expected: usize) {
        loop {
            let opened = self.opened.notified();
            tokio::pin!(opened);
            opened.as_mut().enable();
            if self.calls.load(Ordering::SeqCst) >= expected {
                return;
            }
            opened.await;
        }
    }
}

#[async_trait]
impl Source for RefusedOnceSource {
    fn id(&self) -> &str {
        "refusing-test"
    }

    fn fit(&self, _: &Request) -> Fit {
        Fit::Exact
    }

    async fn probe(&self, _: &Request, _: &dyn Lane) -> Result<Probe, SourceError> {
        Ok(pool_probe())
    }

    fn transfer(&self) -> Transfer<'_> {
        Transfer::Ranged(self)
    }
}

#[async_trait]
impl RangedSource for RefusedOnceSource {
    async fn open(
        &self,
        _: &Request,
        _: &Item,
        range: Range<u64>,
        _: &dyn Lane,
    ) -> Result<Opened, SourceError> {
        let attempt = self.calls.fetch_add(1, Ordering::SeqCst);
        self.opened.notify_one();
        if self.always_refuse || attempt == 0 {
            return Err(if self.transient_once {
                SourceError::Transient {
                    reason: xd_core::source::TransientReason::ServerBusy,
                    retry_after_secs: Some(1),
                }
            } else {
                SourceError::Permanent(Failure::new(self.failure_code))
            });
        }
        self.accepted.fetch_add(1, Ordering::SeqCst);
        Ok(Opened {
            stream: Box::pin(PendingStream),
            start: range.start,
            size: Some(SIZE),
            validator: None,
        })
    }
}

#[tokio::test]
async fn ac1_eight_workers_resize_to_four_at_fifty_percent_without_overlapping_ranges() {
    let state = Arc::new(StateOfServer::default());
    let source = Arc::new(RangeServer(state.clone()));
    let marked = Arc::new(AtomicU64::new(0));
    let work = Arc::new(PoolWork {
        source: source.clone(),
        config: test_pool_config(),
        host: None,
        writer: Mutex::default(),
        file: Mutex::default(),
    });
    let supervisor = Supervisor::new(
        Arc::new(ProgressKeep(marked.clone())),
        work,
        Events(broadcast::channel(16).0),
    );
    supervisor.adopt(snapshot(Some(8)), None).await;

    tokio::time::timeout(Duration::from_secs(2), async {
        while state.active.load(Ordering::SeqCst) != 8 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("eight worker requests should open");

    tokio::time::timeout(Duration::from_secs(2), async {
        while state.sent.load(Ordering::SeqCst) < SIZE / 2 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the transfer should reach 50 percent");
    assert_eq!(
        state.sent.load(Ordering::SeqCst),
        SIZE / 2,
        "the server gate keeps the transfer at 50 percent until resize"
    );
    tokio::time::timeout(Duration::from_secs(3), async {
        while marked.load(Ordering::SeqCst) < SIZE / 2 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the pool marks received bytes after the server stops sending");
    supervisor.resize("dl_test", Some(4)).await.unwrap();
    state.resumed.store(true, Ordering::SeqCst);
    state.resume.notify_waiters();

    let four_open = tokio::time::timeout(Duration::from_secs(2), async {
        while state.active.load(Ordering::SeqCst) != 4 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .is_ok();
    let requested = state.requested.lock().unwrap().len();
    let supervisor_state = supervisor.state("dl_test").await;
    assert!(
        four_open,
        "four connections should remain open within two seconds; active={}, requested={}, state={:?}",
        state.active.load(Ordering::SeqCst),
        requested,
        supervisor_state,
    );
    assert_eq!(state.active.load(Ordering::SeqCst), 4);
    tokio::time::timeout(Duration::from_secs(10), async {
        while supervisor.state("dl_test").await != Some(State::Completed) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("download should finish");

    let requests = state.requested.lock().unwrap().clone();
    let requested_bytes: u64 = requests.iter().map(|range| range.end - range.start).sum();
    assert_eq!(
        requested_bytes, SIZE,
        "no requested byte may be lost or requested twice: {requests:?}"
    );
    for (index, left) in requests.iter().enumerate() {
        for right in requests.iter().skip(index + 1) {
            assert!(
                left.end <= right.start || right.end <= left.start,
                "overlap: {left:?} and {right:?}"
            );
        }
    }
}

#[tokio::test]
async fn ac1_pool_grows_from_four_to_eight_open_connections() {
    let state = Arc::new(StateOfServer::default());
    let source = Arc::new(RangeServer(state.clone()));
    let work = Arc::new(PoolWork {
        source,
        config: test_pool_config(),
        host: None,
        writer: Mutex::default(),
        file: Mutex::default(),
    });
    let supervisor = Supervisor::new(Arc::new(MemoryKeep), work, Events(broadcast::channel(16).0));
    supervisor.adopt(snapshot(Some(4)), None).await;

    tokio::time::timeout(Duration::from_secs(2), async {
        while state.active.load(Ordering::SeqCst) != 4 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("four worker requests should open");
    supervisor.resize("dl_test", Some(8)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while state.active.load(Ordering::SeqCst) != 8 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("the pool should grow to eight requests");
    state.resumed.store(true, Ordering::SeqCst);
    state.resume.notify_waiters();
    tokio::time::timeout(Duration::from_secs(10), async {
        while supervisor.state("dl_test").await != Some(State::Completed) {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("download should finish after growing");
}

#[tokio::test]
async fn pool_uses_configured_automatic_start_when_plan_count_is_none() {
    let (state, supervisor) = start_range_pool(
        PoolConfig {
            auto_start_connections: 4,
            max_connections: 4,
            step_interval: Duration::from_secs(3600),
            ..test_pool_config()
        },
        None,
    )
    .await;
    wait_for_active(&state, 4).await;
    state.resumed.store(true, Ordering::SeqCst);
    state.resume.notify_waiters();
    wait_for_state(&supervisor, State::Completed).await;
}

#[tokio::test]
async fn default_pool_starts_eight_workers_for_a_resumable_download() {
    let (state, supervisor) = start_range_pool(PoolConfig::default(), None).await;
    tokio::time::timeout(
        Duration::from_secs(2),
        wait_for_active(&state, usize::from(DEFAULT_CONNECTIONS_PER_FILE)),
    )
    .await
    .expect("the default pool should open eight ranged worker requests");
    assert_eq!(
        state.active.load(Ordering::SeqCst),
        usize::from(DEFAULT_CONNECTIONS_PER_FILE)
    );
    state.resumed.store(true, Ordering::SeqCst);
    state.resume.notify_waiters();
    wait_for_state(&supervisor, State::Completed).await;
}

#[tokio::test]
async fn pool_uses_fixed_default_when_automatic_tuning_is_off() {
    let (state, supervisor) = start_range_pool(
        PoolConfig {
            auto_tuning: false,
            step_interval: Duration::from_secs(3600),
            ..test_pool_config()
        },
        None,
    )
    .await;
    wait_for_active(&state, 8).await;
    supervisor.resize("dl_test", Some(8)).await.unwrap();
    tokio::task::yield_now().await;
    supervisor.resize("dl_test", None).await.unwrap();
    state.resumed.store(true, Ordering::SeqCst);
    state.resume.notify_waiters();
    wait_for_state(&supervisor, State::Completed).await;
}

#[tokio::test]
async fn runtime_resize_selects_explicit_count_then_restores_automatic_selection() {
    let state = Arc::new(StateOfServer::default());
    let source = Arc::new(RangeServer(state.clone()));
    let marked = Arc::new(AtomicU64::new(0));
    let work = Arc::new(PoolWork {
        source,
        config: PoolConfig {
            step_interval: Duration::from_secs(3600),
            ..test_pool_config()
        },
        host: None,
        writer: Mutex::default(),
        file: Mutex::default(),
    });
    let supervisor = Supervisor::new(
        Arc::new(ProgressKeep(marked.clone())),
        work,
        Events(broadcast::channel(16).0),
    );
    supervisor.adopt(snapshot(None), None).await;
    wait_for_active(&state, usize::from(DEFAULT_CONNECTIONS_PER_FILE)).await;
    while state.sent.load(Ordering::SeqCst) < SIZE / 2 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    while marked.load(Ordering::SeqCst) < SIZE / 2 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    supervisor.resize("dl_test", Some(3)).await.unwrap();
    tokio::task::yield_now().await;
    supervisor.resize("dl_test", Some(2)).await.unwrap();
    state.resumed.store(true, Ordering::SeqCst);
    state.resume.notify_waiters();
    supervisor.resize("dl_test", None).await.unwrap();
    tokio::task::yield_now().await;
    wait_for_active(&state, usize::from(DEFAULT_CONNECTIONS_PER_FILE)).await;
    wait_for_state(&supervisor, State::Completed).await;
    supervisor.close().await;
}

#[tokio::test]
async fn a_refused_connection_reduces_automatic_workers_and_pauses_growth() {
    let source = Arc::new(RefusedOnceSource::new());
    let supervisor = start_refusing_pool(
        source.clone(),
        Arc::new(HostLimitsMemory::default()),
        None,
        None,
        PoolConfig {
            step_interval: Duration::from_millis(20),
            refusal_pause: Duration::from_millis(600),
            ..test_pool_config()
        },
    )
    .await;
    source.wait_for_calls(8).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(source.accepted.load(Ordering::SeqCst), 7);
    assert_eq!(source.calls.load(Ordering::SeqCst), 8);
    assert_eq!(supervisor.state("dl_test").await, Some(State::Running));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(source.calls.load(Ordering::SeqCst), 8);
    source.wait_for_calls(9).await;
    assert!(source.calls.load(Ordering::SeqCst) >= 9);
    supervisor.close().await;
}

#[tokio::test]
async fn automatic_pool_retries_after_refusals_leave_no_workers() {
    let source = Arc::new(RefusedOnceSource::always_refuse());
    let supervisor = start_refusing_pool(
        source.clone(),
        Arc::new(HostLimitsMemory::default()),
        None,
        None,
        PoolConfig {
            step_interval: Duration::from_millis(20),
            refusal_pause: Duration::from_millis(200),
            ..test_pool_config()
        },
    )
    .await;
    source.wait_for_calls(8).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(source.accepted.load(Ordering::SeqCst), 0);
    assert_eq!(source.calls.load(Ordering::SeqCst), 8);
    assert_eq!(supervisor.state("dl_test").await, Some(State::Running));

    source.wait_for_calls(9).await;
    assert!(source.calls.load(Ordering::SeqCst) >= 9);
    supervisor.close().await;
}

#[tokio::test]
async fn non_refusal_errors_remain_fatal_in_automatic_mode() {
    let source = Arc::new(RefusedOnceSource::always_fail_with("source.busy"));
    let work = Arc::new(PoolWork {
        source,
        config: test_pool_config(),
        host: None,
        writer: Mutex::default(),
        file: Mutex::default(),
    });
    let supervisor = Supervisor::new(Arc::new(MemoryKeep), work, Events(broadcast::channel(16).0));
    supervisor.adopt(snapshot(None), None).await;
    wait_for_state(&supervisor, State::Failed).await;
    assert_eq!(
        supervisor
            .snapshot("dl_test")
            .await
            .unwrap()
            .failure
            .unwrap()
            .code,
        "source.busy"
    );
    supervisor.close().await;
}

#[tokio::test]
async fn explicit_connection_count_keeps_refusal_as_a_download_failure() {
    let source = Arc::new(RefusedOnceSource::new());
    let work = Arc::new(PoolWork {
        source: source.clone(),
        config: test_pool_config(),
        host: None,
        writer: Mutex::default(),
        file: Mutex::default(),
    });
    let supervisor = Supervisor::new(Arc::new(MemoryKeep), work, Events(broadcast::channel(16).0));
    supervisor.adopt(snapshot(Some(4)), None).await;
    wait_for_state(&supervisor, State::Failed).await;
    assert_eq!(
        supervisor
            .snapshot("dl_test")
            .await
            .unwrap()
            .failure
            .unwrap()
            .code,
        "source.refused"
    );
    supervisor.close().await;
}
