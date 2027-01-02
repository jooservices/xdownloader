//! Owns the workers for one file, schedules disjoint ranges, and applies live resize requests.

use super::{
    AttemptClock, DEFAULT_CONNECTIONS_PER_FILE, DEFAULT_RANGE_REQUEST_SIZE, RaceCoordinator, Worker,
};
use crate::{
    control::{Failure, Stop},
    hosts::HostLimits,
    lane::Lane,
    planner::{self, Next, Piece, RacePolicy, WorkerId},
    resume::SavedPiece,
    source::{Item, Request, Source, SourceError, Transfer, TransientReason},
    supervisor::Report,
    transition::Signal,
    tuner::{self, Sample},
    writer::{Chunk, Writer},
};
use std::{
    collections::BTreeMap,
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinHandle;

const CHECKPOINT_BYTES: u64 = 64 * 1024 * 1024;
const CHECKPOINT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// Worker-pool inputs that the caller may tune.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolConfig {
    /// Fixed fallback count when automatic selection is disabled.
    pub default_connections: u16,
    /// Whether automatic connection selection is enabled for plans with no explicit count.
    pub auto_tuning: bool,
    /// Initial count when automatic selection starts.
    pub auto_start_connections: u16,
    /// Highest count the automatic tuner may select.
    pub max_connections: u16,
    /// Time between automatic speed measurements and count changes.
    pub step_interval: Duration,
    /// Time to wait before automatic selection probes above a refused count again.
    pub refusal_pause: Duration,
    /// Required percentage increase before automatic selection grows the count.
    pub growth_threshold_percent: u16,
    /// Minimum range length the planner can split or consider for a race.
    pub min_split: u64,
    /// The maximum number of bytes requested by one source open.
    pub range_request_size: u64,
    /// Thresholds used by the planner when a free worker may race a slow range.
    pub race_policy: RacePolicy,
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            default_connections: DEFAULT_CONNECTIONS_PER_FILE,
            auto_tuning: true,
            auto_start_connections: DEFAULT_CONNECTIONS_PER_FILE,
            max_connections: super::MAX_CONNECTIONS_PER_FILE,
            step_interval: Duration::from_secs(3),
            refusal_pause: Duration::from_secs(60),
            growth_threshold_percent: 10,
            min_split: planner::DEFAULT_MIN_SPLIT,
            range_request_size: DEFAULT_RANGE_REQUEST_SIZE,
            race_policy: RacePolicy::default(),
        }
    }
}

impl PoolConfig {
    fn validate(self, user_rule: Option<u16>) -> Result<(), SourceError> {
        if !(1..=super::MAX_CONNECTIONS_PER_FILE).contains(&self.default_connections)
            || !(super::MIN_CONNECTIONS_PER_FILE..=super::MAX_CONNECTIONS_PER_FILE)
                .contains(&self.max_connections)
            || !(super::MIN_CONNECTIONS_PER_FILE..=self.max_connections)
                .contains(&self.auto_start_connections)
            || self.step_interval.is_zero()
            || self.min_split == 0
            || self.range_request_size == 0
            || user_rule.is_some_and(|count| {
                !(super::MIN_CONNECTIONS_PER_FILE..=super::MAX_CONNECTIONS_PER_FILE)
                    .contains(&count)
            })
        {
            return Err(permanent("core.connections"));
        }
        Ok(())
    }
}

/// Whether the pool wrote every missing byte or stopped after finishing its current reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PoolEnd {
    /// Every planned byte was written.
    Complete,
    /// The download was stopped. The caller can checkpoint and resume from the writer mark.
    Stopped,
}

/// The result of one pool run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolResult {
    /// How the run ended.
    pub end: PoolEnd,
    /// Whether the source supports independent range requests.
    pub resumable: bool,
}

/// Inputs for one file's worker-pool run.
pub struct PoolJob {
    /// Source that supplies range requests.
    pub source: Arc<dyn Source>,
    /// Request passed to the source for each range.
    pub request: Request,
    /// Probed file metadata.
    pub item: Item,
    /// Network lane used by the source.
    pub lane: Arc<dyn Lane>,
    /// Writer shared by all workers.
    pub writer: Arc<Mutex<Writer>>,
    /// Saved file ranges used to resume the download.
    pub pieces: Vec<SavedPiece>,
    /// Whether independent range requests are supported.
    pub resumable: bool,
    /// Optional progress channel for bytes written.
    pub progress: Option<mpsc::Sender<u64>>,
    /// Host key used for remembered limits, if the caller has one.
    pub host: Option<String>,
    /// Store used to remember refused host limits, if configured.
    pub host_limits: Option<Arc<dyn HostLimits>>,
    /// Explicit per-host connection count, which overrides a learned value.
    pub user_rule: Option<u16>,
}

/// Runs the workers that transfer one file.
pub struct ConnectionPool {
    config: PoolConfig,
}

impl ConnectionPool {
    /// Builds a pool. Automatic selection and its fixed fallback start at eight.
    pub fn new(config: PoolConfig) -> Self {
        Self { config }
    }

    /// Runs until all missing bytes are written or `stop` is received.
    ///
    /// A non-resumable source gets one worker and one request for the whole file. For resumable
    /// sources, workers request at most `range_request_size` bytes at once; on resize each finishes
    /// its current request, and only never-requested bytes return to the planner.
    pub async fn run(
        &self,
        job: PoolJob,
        report: &Report,
        mut stop: Stop,
    ) -> Result<PoolResult, SourceError> {
        self.config.validate(job.user_rule)?;
        let mut config = self.config;
        let remembered = match (&job.host, &job.host_limits, job.user_rule) {
            (Some(host), Some(limits), None) => limits.get(host).await,
            _ => None,
        };
        let host_cap = job.user_rule.or(remembered);
        if let Some(rule) = job.user_rule {
            config.max_connections = rule;
            config.auto_start_connections = rule;
            config.default_connections = rule;
        } else if let Some(remembered) = remembered {
            config.max_connections = config.max_connections.min(remembered);
            config.auto_start_connections = config.auto_start_connections.min(remembered);
            config.default_connections = config.default_connections.min(remembered);
        }
        let size = job
            .item
            .size
            .ok_or_else(|| permanent("source.size_unknown"))?;
        if !matches!(job.source.transfer(), Transfer::Ranged(_)) {
            return Err(permanent("source.unsupported"));
        }
        if size == 0 || complete(&job.pieces) {
            return Ok(PoolResult {
                end: PoolEnd::Complete,
                resumable: job.resumable,
            });
        }

        let mut updates = report.connection_updates();
        let requested = *updates.borrow();
        let requested = if let Some(rule) = job.user_rule {
            Some(rule)
        } else if host_cap.is_some() {
            requested.map(|count| count.min(config.max_connections))
        } else {
            requested
        };
        let desired = desired_count(requested, config)?;
        PoolState::new(
            job,
            desired,
            requested.is_none() && config.auto_tuning,
            size,
            report.attempt(),
            config,
            host_cap.is_some(),
        )
        .run(config, report, &mut updates, &mut stop)
        .await
    }
}

fn complete(pieces: &[SavedPiece]) -> bool {
    pieces
        .iter()
        .all(|piece| piece.done >= piece.end - piece.start)
}

fn should_continue(ending: Option<PoolEnd>, workers: usize, automatic: bool) -> bool {
    ending.is_none() && (workers > 0 || automatic)
}

struct PoolState {
    writer: Arc<Mutex<Writer>>,
    progress: Option<mpsc::Sender<u64>>,
    map: Vec<Piece>,
    resumable: bool,
    desired: u16,
    automatic: bool,
    seed_total: u16,
    factory: WorkerFactory,
    workers: BTreeMap<WorkerId, WorkerSlot>,
    events_rx: mpsc::Receiver<WorkerEvent>,
    race: RaceCoordinator,
    race_winner: Option<WorkerId>,
    speed_samples: Vec<u64>,
    ending: Option<PoolEnd>,
    failure: Option<SourceError>,
    checkpoint_bytes: u64,
    checkpoint_since: Instant,
    watching_updates: bool,
    seed_workers: u16,
    tuner: AutoTuner,
    host: Option<String>,
    host_limits: Option<Arc<dyn HostLimits>>,
    user_rule: Option<u16>,
    host_limited: bool,
}

impl PoolState {
    fn new(
        job: PoolJob,
        requested: u16,
        automatic: bool,
        size: u64,
        attempt: u32,
        config: PoolConfig,
        host_limited: bool,
    ) -> Self {
        let host = job.host.clone();
        let host_limits = job.host_limits.clone();
        let user_rule = job.user_rule;
        let resumable = job.resumable;
        let automatic = automatic && resumable;
        let desired = if job.resumable { requested } else { 1 };
        let map = if job.resumable {
            missing_pieces(&job.pieces)
        } else {
            vec![Piece {
                start: 0,
                end: size,
                done: 0,
                worker: None,
                bytes_per_sec: 0,
            }]
        };
        let attempts = AttemptClock::new(attempt);
        let (events_tx, events_rx) = mpsc::channel(128);
        let factory = WorkerFactory::new(
            job.source,
            job.request,
            job.item,
            job.lane,
            events_tx,
            attempts,
            if job.resumable {
                config.range_request_size
            } else {
                size
            },
        );
        Self {
            writer: job.writer,
            progress: job.progress,
            map,
            resumable,
            desired,
            automatic,
            seed_total: desired,
            factory,
            workers: BTreeMap::new(),
            events_rx,
            race: RaceCoordinator::default(),
            race_winner: None,
            speed_samples: Vec::new(),
            ending: None,
            failure: None,
            checkpoint_bytes: 0,
            checkpoint_since: Instant::now(),
            watching_updates: true,
            seed_workers: if job.resumable { desired } else { 0 },
            tuner: AutoTuner::new(),
            host,
            host_limits,
            user_rule,
            host_limited,
        }
    }

    async fn run(
        mut self,
        config: PoolConfig,
        report: &Report,
        updates: &mut watch::Receiver<Option<u16>>,
        stop: &mut Stop,
    ) -> Result<PoolResult, SourceError> {
        self.factory.spawn_to(self.desired, &mut self.workers);
        while should_continue(self.ending, self.workers.len(), self.automatic) {
            self.dispatch_available(config).await?;
            match self.next_wake(updates, stop, config).await {
                PoolWake::Stopped => self.stop(),
                PoolWake::Resized(changed) => self.apply_resize(changed, updates, config)?,
                PoolWake::Checkpoint => self.checkpoint(report).await,
                PoolWake::Event(Some(event)) => self.handle_event(event, report, config).await,
                PoolWake::Tune => self.apply_tuning(config).await,
                PoolWake::Event(None) => break,
            }
        }
        report.signal(Signal::Checkpoint).await;
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        Ok(PoolResult {
            end: self.ending.unwrap_or(PoolEnd::Complete),
            resumable: self.resumable,
        })
    }

    async fn next_wake(
        &mut self,
        updates: &mut watch::Receiver<Option<u16>>,
        stop: &mut Stop,
        config: PoolConfig,
    ) -> PoolWake {
        let can_stop = self.ending.is_none();
        let can_resize = can_stop && self.watching_updates && self.resumable;
        tokio::select! {
            () = stop.wait(), if can_stop => PoolWake::Stopped,
            changed = updates.changed(), if can_resize => PoolWake::Resized(changed),
            () = wait_for_checkpoint(self.checkpoint_since, self.checkpoint_bytes), if can_stop => PoolWake::Checkpoint,
            () = wait_for_tuning(&self.tuner, config.step_interval), if can_stop && self.automatic => PoolWake::Tune,
            event = self.events_rx.recv() => PoolWake::Event(event),
        }
    }

    async fn dispatch_available(&mut self, config: PoolConfig) -> Result<(), SourceError> {
        if self.ending.is_some() {
            return Ok(());
        }
        if self.resumable {
            dispatch_planned(
                &mut self.map,
                &mut self.workers,
                &mut self.race,
                config,
                free_speed(&self.speed_samples),
                &mut self.seed_workers,
                self.seed_total,
            )
            .await?;
        } else {
            self.dispatch_non_resumable().await?;
        }
        self.finish_if_complete();
        Ok(())
    }

    async fn dispatch_non_resumable(&mut self) -> Result<(), SourceError> {
        let (Some(id), Some(piece)) = (
            idle_worker(&self.workers),
            self.map.iter().find(|piece| piece.worker.is_none()),
        ) else {
            return Ok(());
        };
        let range = piece.start..piece.end;
        claim(&mut self.map, range.clone(), id)?;
        dispatch(&mut self.workers, id, range, id).await
    }

    fn finish_if_complete(&mut self) {
        if self.map.is_empty() && self.workers.values().all(|worker| worker.active.is_none()) {
            self.ending = Some(PoolEnd::Complete);
            stop_workers(&mut self.workers);
        }
    }

    fn stop(&mut self) {
        self.ending = Some(PoolEnd::Stopped);
        stop_workers(&mut self.workers);
    }

    fn apply_resize(
        &mut self,
        changed: Result<(), watch::error::RecvError>,
        updates: &mut watch::Receiver<Option<u16>>,
        config: PoolConfig,
    ) -> Result<(), SourceError> {
        if changed.is_err() {
            self.watching_updates = false;
            return Ok(());
        }
        let mut requested = *updates.borrow_and_update();
        requested = capped_request(requested, config, self.host_limited);
        self.desired = desired_count(requested, config)?;
        self.automatic = requested.is_none() && config.auto_tuning && self.resumable;
        if self.automatic {
            self.tuner = AutoTuner::new();
            self.seed_total = self.desired;
            self.seed_workers = self.desired;
        }
        self.factory.resize(self.desired, &mut self.workers);
        Ok(())
    }

    async fn handle_event(&mut self, event: WorkerEvent, report: &Report, config: PoolConfig) {
        match event {
            WorkerEvent::Chunk { id, chunk } => self.handle_chunk(id, chunk, report).await,
            WorkerEvent::Ended { id, result } => self.handle_ended(id, result, config).await,
        }
    }

    async fn handle_chunk(&mut self, id: WorkerId, chunk: Chunk, report: &Report) {
        let len = u64::try_from(chunk.data.len()).unwrap_or(u64::MAX);
        let write_result = { self.writer.lock().await.write(chunk).await };
        if let Err(error) = write_result {
            self.fail(SourceError::Permanent(error));
            return;
        }
        if let Some(progress) = &self.progress {
            let _ = progress.send(len).await;
        }
        self.checkpoint_bytes = self.checkpoint_bytes.saturating_add(len);
        if self.automatic {
            self.tuner.note_bytes(len);
        }
        self.record_progress(id, len);
        self.maybe_checkpoint(report).await;
    }

    fn record_progress(&mut self, id: WorkerId, len: u64) {
        let active_race = self.race.active().cloned();
        let just_finished = update_progress(
            &mut self.map,
            self.workers.get_mut(&id),
            id,
            len,
            active_race.as_ref(),
        );
        if let Some(assignment) = just_finished {
            self.finish_assignment(id, assignment, active_race);
        }
    }

    fn finish_assignment(
        &mut self,
        id: WorkerId,
        assignment: Assignment,
        active_race: Option<crate::planner::Race>,
    ) {
        let rate = assignment.speed();
        if rate > 0 {
            self.speed_samples.push(rate);
        }
        let Some(active_race) =
            active_race.filter(|active| id == active.first || id == active.second)
        else {
            remove_owned(&mut self.map, id);
            return;
        };
        let loser = if id == active_race.first {
            active_race.second
        } else {
            active_race.first
        };
        self.race_winner = Some(id);
        if let Some(worker) = self.workers.get_mut(&loser) {
            worker.draining = true;
            worker.stop.send_replace(true);
        }
    }

    async fn maybe_checkpoint(&mut self, report: &Report) {
        if self.checkpoint_bytes < CHECKPOINT_BYTES
            && self.checkpoint_since.elapsed() < CHECKPOINT_INTERVAL
        {
            return;
        }
        self.checkpoint(report).await;
    }

    async fn checkpoint(&mut self, report: &Report) {
        self.checkpoint_bytes = 0;
        self.checkpoint_since = Instant::now();
        report.signal(Signal::Checkpoint).await;
    }

    async fn handle_ended(
        &mut self,
        id: WorkerId,
        result: Result<(), SourceError>,
        config: PoolConfig,
    ) {
        let Some(mut worker) = self.workers.remove(&id) else {
            return;
        };
        let ended_assignment = worker.active.take();
        let _ = worker.task.await;
        self.resolve_race_after_end(id).await;
        self.return_unfinished(ended_assignment);
        if let Err(error) = result {
            self.handle_failure(error, config).await;
        }
        if self.ending.is_none() && (!self.automatic || !self.tuner.is_paused(Instant::now())) {
            self.factory.spawn_to(self.desired, &mut self.workers);
        }
    }

    async fn handle_failure(&mut self, error: SourceError, config: PoolConfig) {
        if is_refusal(&error) && self.automatic {
            let now = Instant::now();
            self.remember_limit(self.desired).await;
            self.desired = self.tuner.refused(self.desired, now, config);
            self.factory.drain_to(self.desired, &mut self.workers);
            return;
        }
        if self.automatic && is_server_busy(&error) {
            self.remember_limit(self.desired).await;
        }
        self.fail(error);
    }

    async fn apply_tuning(&mut self, config: PoolConfig) {
        let now = Instant::now();
        let current = self.desired;
        let next = self.tuner.next(current, now, config);
        remember_slowdown(
            self.host.as_deref(),
            self.host_limits.as_deref(),
            self.user_rule,
            current,
            next,
        )
        .await;
        self.desired = next;
        if self.tuner.is_paused(now) {
            self.factory.drain_to(self.desired, &mut self.workers);
        } else {
            self.factory.resize(self.desired, &mut self.workers);
        }
    }

    async fn remember_limit(&self, current: u16) {
        if self.user_rule.is_none()
            && let (Some(host), Some(limits)) = (&self.host, &self.host_limits)
        {
            limits.learn(host, current).await;
        }
    }

    async fn resolve_race_after_end(&mut self, id: WorkerId) {
        let Some(active_race) = self.race.active().cloned() else {
            return;
        };
        if id == active_race.second {
            let winner = self.race_winner.unwrap_or(active_race.first);
            let mut writer = self.writer.lock().await;
            let _ = self
                .race
                .finish_with_attempts(winner, &mut writer, &self.factory.attempts);
            if self.race_winner.is_some() {
                remove_owned(&mut self.map, active_race.first);
            }
            self.race_winner = None;
        } else if id == active_race.first && self.race_winner.is_none() {
            let mut writer = self.writer.lock().await;
            let _ = self.race.finish_with_attempts(
                active_race.second,
                &mut writer,
                &self.factory.attempts,
            );
            remove_owned(&mut self.map, active_race.first);
        }
    }

    fn return_unfinished(&mut self, assignment: Option<Assignment>) {
        if self.race.active().is_some() || self.race_winner.is_some() || self.failure.is_some() {
            return;
        }
        let Some(assignment) =
            assignment.filter(|assignment| assignment.cursor < assignment.range.end)
        else {
            return;
        };
        remove_owned(&mut self.map, assignment.owner);
        self.map.push(Piece {
            start: assignment.cursor,
            end: assignment.range.end,
            done: 0,
            worker: None,
            bytes_per_sec: 0,
        });
        self.map.sort_by_key(|piece| piece.start);
    }

    fn fail(&mut self, error: SourceError) {
        if self.failure.is_some() {
            return;
        }
        self.failure = Some(error);
        self.ending = Some(PoolEnd::Stopped);
        stop_workers(&mut self.workers);
    }
}

async fn remember_slowdown(
    host: Option<&str>,
    limits: Option<&dyn HostLimits>,
    user_rule: Option<u16>,
    current: u16,
    next: u16,
) {
    if next >= current || user_rule.is_some() {
        return;
    }
    if let (Some(host), Some(limits)) = (host, limits) {
        limits.learn(host, current).await;
    }
}

struct WorkerSlot {
    jobs: mpsc::Sender<Range<u64>>,
    stop: watch::Sender<bool>,
    drain: watch::Sender<bool>,
    task: JoinHandle<()>,
    active: Option<Assignment>,
    draining: bool,
}

struct Assignment {
    range: Range<u64>,
    cursor: u64,
    owner: WorkerId,
    started: Instant,
    bytes: u64,
}

impl Assignment {
    fn speed(&self) -> u64 {
        let elapsed = self.started.elapsed().as_nanos().max(1);
        (u128::from(self.bytes) * 1_000_000_000 / elapsed).min(u128::from(u64::MAX)) as u64
    }
}

enum WorkerEvent {
    Chunk {
        id: WorkerId,
        chunk: Chunk,
    },
    Ended {
        id: WorkerId,
        result: Result<(), SourceError>,
    },
}

enum PoolWake {
    Stopped,
    Resized(Result<(), watch::error::RecvError>),
    Checkpoint,
    Tune,
    Event(Option<WorkerEvent>),
}

fn permanent(code: &str) -> SourceError {
    SourceError::Permanent(Failure::new(code))
}

async fn wait_for_checkpoint(since: Instant, bytes: u64) {
    if bytes == 0 {
        return std::future::pending().await;
    }
    let remaining = CHECKPOINT_INTERVAL.saturating_sub(since.elapsed());
    if !remaining.is_zero() {
        tokio::time::sleep(remaining).await;
    }
}

async fn wait_for_tuning(tuner: &AutoTuner, interval: Duration) {
    let remaining = interval.saturating_sub(tuner.last_step.elapsed());
    if !remaining.is_zero() {
        tokio::time::sleep(remaining).await;
    }
}

fn desired_count(requested: Option<u16>, config: PoolConfig) -> Result<u16, SourceError> {
    let fallback = if config.auto_tuning {
        config.auto_start_connections
    } else {
        config.default_connections
    };
    let count = requested.unwrap_or(fallback);
    if !(super::MIN_CONNECTIONS_PER_FILE..=super::MAX_CONNECTIONS_PER_FILE).contains(&count) {
        return Err(permanent("core.connections"));
    }
    Ok(count)
}

fn capped_request(requested: Option<u16>, config: PoolConfig, host_limited: bool) -> Option<u16> {
    if host_limited {
        requested.map(|count| count.min(config.max_connections))
    } else {
        requested
    }
}

struct AutoTuner {
    history: Vec<Sample>,
    last_step: Instant,
    window_bytes: u64,
    refusal_limit: Option<u16>,
    paused_until: Option<Instant>,
}

impl AutoTuner {
    fn new() -> Self {
        Self {
            history: Vec::new(),
            last_step: Instant::now(),
            window_bytes: 0,
            refusal_limit: None,
            paused_until: None,
        }
    }

    fn note_bytes(&mut self, bytes: u64) {
        self.window_bytes = self.window_bytes.saturating_add(bytes);
    }

    fn next(&mut self, current: u16, now: Instant, config: PoolConfig) -> u16 {
        let elapsed = now.duration_since(self.last_step).as_nanos().max(1);
        let bytes_per_sec = (u128::from(self.window_bytes) * 1_000_000_000 / elapsed)
            .min(u128::from(u64::MAX)) as u64;
        self.last_step = now;
        self.window_bytes = 0;
        if self.paused_until.is_some_and(|until| now >= until) {
            self.paused_until = None;
            self.refusal_limit = None;
            self.history.clear();
        }
        self.history.push(Sample {
            connections: current,
            bytes_per_sec,
            refused: false,
        });
        if self.history.len() > 64 {
            let remove = self.history.len() - 64;
            self.history.drain(..remove);
        }
        let limit = self
            .refusal_limit
            .map_or(config.max_connections, |refused| {
                config.max_connections.min(refused)
            });
        tuner::step_with_threshold(&self.history, limit, config.growth_threshold_percent)
    }

    fn refused(&mut self, current: u16, now: Instant, config: PoolConfig) -> u16 {
        let refusal = Sample {
            connections: current,
            bytes_per_sec: 0,
            refused: true,
        };
        let lower = tuner::step_with_threshold(
            &[refusal],
            config.max_connections,
            config.growth_threshold_percent,
        );
        self.last_step = now;
        self.window_bytes = 0;
        self.refusal_limit = Some(lower);
        self.paused_until = Some(now + config.refusal_pause);
        self.history = vec![Sample {
            connections: lower,
            bytes_per_sec: 0,
            refused: false,
        }];
        lower
    }

    fn is_paused(&self, now: Instant) -> bool {
        self.paused_until.is_some_and(|until| now < until)
    }
}

fn is_refusal(error: &SourceError) -> bool {
    matches!(error, SourceError::Permanent(failure) if failure.code == "source.refused")
}

fn is_server_busy(error: &SourceError) -> bool {
    matches!(
        error,
        SourceError::Transient {
            reason: TransientReason::ServerBusy,
            ..
        }
    )
}

fn missing_pieces(saved: &[SavedPiece]) -> Vec<Piece> {
    saved
        .iter()
        .filter_map(|piece| {
            let start = piece.start.saturating_add(piece.done).min(piece.end);
            (start < piece.end).then_some(Piece {
                start,
                end: piece.end,
                done: 0,
                worker: None,
                bytes_per_sec: 0,
            })
        })
        .collect()
}

struct WorkerFactory {
    source: Arc<dyn Source>,
    request: Request,
    item: Item,
    lane: Arc<dyn Lane>,
    events: mpsc::Sender<WorkerEvent>,
    attempts: AttemptClock,
    range_size: u64,
    next_id: u32,
}

impl WorkerFactory {
    fn new(
        source: Arc<dyn Source>,
        request: Request,
        item: Item,
        lane: Arc<dyn Lane>,
        events: mpsc::Sender<WorkerEvent>,
        attempts: AttemptClock,
        range_size: u64,
    ) -> Self {
        Self {
            source,
            request,
            item,
            lane,
            events,
            attempts,
            range_size,
            next_id: 0,
        }
    }

    fn spawn_to(&mut self, desired: u16, workers: &mut BTreeMap<WorkerId, WorkerSlot>) {
        while workers.len() < desired as usize {
            self.spawn_one(workers);
        }
    }

    fn resize(&mut self, desired: u16, workers: &mut BTreeMap<WorkerId, WorkerSlot>) {
        self.drain_to(desired, workers);
        self.spawn_to(desired, workers);
    }

    fn drain_to(&mut self, desired: u16, workers: &mut BTreeMap<WorkerId, WorkerSlot>) {
        drain_workers_to(desired, workers);
    }

    fn spawn_one(&mut self, workers: &mut BTreeMap<WorkerId, WorkerSlot>) {
        let id = WorkerId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        let (jobs, jobs_rx) = mpsc::channel(1);
        let (stop, stop_rx) = watch::channel(false);
        let (drain, drain_rx) = watch::channel(false);
        let (out, mut out_rx) = mpsc::channel(4);
        let worker = Worker::with_attempt_clock(id, self.attempts.clone())
            .with_request(self.request.clone())
            .with_range_size(self.range_size)
            .with_drain(drain_rx);
        let source = Arc::clone(&self.source);
        let item = self.item.clone();
        let lane = Arc::clone(&self.lane);
        let worker_stop = Stop(stop_rx);
        let events = self.events.clone();
        let task = tokio::spawn(async move {
            let run = tokio::spawn(worker.run(source, item, lane, jobs_rx, out, worker_stop));
            while let Some(chunk) = out_rx.recv().await {
                if events.send(WorkerEvent::Chunk { id, chunk }).await.is_err() {
                    return;
                }
            }
            let result = run.await.unwrap_or(Err(SourceError::Transient {
                reason: TransientReason::Interrupted,
                retry_after_secs: None,
            }));
            let _ = events.send(WorkerEvent::Ended { id, result }).await;
        });
        workers.insert(
            id,
            WorkerSlot {
                jobs,
                stop,
                drain,
                task,
                active: None,
                draining: false,
            },
        );
    }
}

fn drain_workers_to(desired: u16, workers: &mut BTreeMap<WorkerId, WorkerSlot>) {
    let mut count = active_count(workers);
    for worker in workers.values_mut().rev() {
        if count <= desired as usize {
            break;
        }
        if !worker.draining {
            worker.draining = true;
            worker.drain.send_replace(true);
            count -= 1;
        }
    }
}

fn active_count(workers: &BTreeMap<WorkerId, WorkerSlot>) -> usize {
    workers.values().filter(|worker| !worker.draining).count()
}

fn idle_worker(workers: &BTreeMap<WorkerId, WorkerSlot>) -> Option<WorkerId> {
    workers
        .iter()
        .find(|(_, worker)| !worker.draining && worker.active.is_none())
        .map(|(id, _)| *id)
}

async fn dispatch(
    workers: &mut BTreeMap<WorkerId, WorkerSlot>,
    id: WorkerId,
    range: Range<u64>,
    owner: WorkerId,
) -> Result<(), SourceError> {
    let worker = workers
        .get_mut(&id)
        .ok_or_else(|| permanent("source.interrupted"))?;
    worker.active = Some(Assignment {
        cursor: range.start,
        range: range.clone(),
        owner,
        started: Instant::now(),
        bytes: 0,
    });
    worker
        .jobs
        .send(range)
        .await
        .map_err(|_| permanent("source.interrupted"))
}

async fn dispatch_planned(
    map: &mut Vec<Piece>,
    workers: &mut BTreeMap<WorkerId, WorkerSlot>,
    race: &mut RaceCoordinator,
    config: PoolConfig,
    free_speed: u64,
    seed_workers: &mut u16,
    seed_total: u16,
) -> Result<(), SourceError> {
    loop {
        let Some(idle) = idle_worker(workers) else {
            return Ok(());
        };
        if race.active().is_some() {
            return Ok(());
        }
        match planner::next(map, free_speed, config.min_split) {
            Next::Take(range) => {
                let range = if *seed_workers > 0 {
                    let seed_range_size = seed_range_size(map, config, *seed_workers, seed_total);
                    *seed_workers -= 1;
                    initial_prefix(map, seed_range_size).unwrap_or(range)
                } else if active_count(workers) == 1 {
                    minimum_take(map, prefix_take(map, range), config.min_split)
                } else {
                    minimum_take(map, range, config.min_split)
                };
                claim(map, range.clone(), idle)?;
                dispatch(workers, idle, range, idle).await?;
            }
            Next::Race(_) => {
                let Some(planned) =
                    race.plan(map, free_speed, config.min_split, config.race_policy, idle)
                else {
                    return Ok(());
                };
                race.start(planned.clone())
                    .map_err(|_| permanent("source.race"))?;
                dispatch(workers, idle, planned.range, planned.first).await?;
            }
            Next::Nothing => {
                if let Some(piece) = map.iter().find(|piece| piece.worker.is_none()) {
                    let range = piece.start..piece.end;
                    claim(map, range.clone(), idle)?;
                    dispatch(workers, idle, range, idle).await?;
                    continue;
                }
                return Ok(());
            }
        }
    }
}

fn minimum_take(map: &[Piece], range: Range<u64>, min_split: u64) -> Range<u64> {
    if range.end.saturating_sub(range.start) >= min_split {
        return range;
    }
    let Some(piece) = map.iter().find(|piece| {
        piece.worker.is_none() && piece.start <= range.start && range.end <= piece.end
    }) else {
        return range;
    };
    range.end.saturating_sub(min_split).max(piece.start)..range.end
}

fn prefix_take(map: &[Piece], range: Range<u64>) -> Range<u64> {
    let Some(piece) = map.iter().find(|piece| {
        piece.worker.is_none() && piece.start <= range.start && range.end <= piece.end
    }) else {
        return range;
    };
    let length = range.end - range.start;
    piece.start..piece.start.saturating_add(length).min(piece.end)
}

fn initial_prefix(map: &[Piece], seed_range_size: u64) -> Option<Range<u64>> {
    map.iter()
        .find(|piece| piece.worker.is_none() && piece.start < piece.end)
        .map(|piece| piece.start..piece.start.saturating_add(seed_range_size).min(piece.end))
}

fn seed_range_size(
    map: &[Piece],
    config: PoolConfig,
    workers_left: u16,
    workers_total: u16,
) -> u64 {
    let missing = map
        .iter()
        .filter(|piece| piece.worker.is_none())
        .fold(0_u64, |sum, piece| {
            sum.saturating_add(piece.end.saturating_sub(piece.start))
        });
    let target = if workers_left == workers_total {
        config.range_request_size
    } else {
        missing.div_ceil(u64::from(workers_left))
    };
    target.max(config.min_split)
}

fn claim(map: &mut Vec<Piece>, range: Range<u64>, worker: WorkerId) -> Result<(), SourceError> {
    let Some(index) = map.iter().position(|piece| {
        piece.worker.is_none() && piece.start <= range.start && range.end <= piece.end
    }) else {
        return Err(permanent("source.range"));
    };
    let piece = map.remove(index);
    if piece.start < range.start {
        map.push(Piece {
            start: piece.start,
            end: range.start,
            done: 0,
            worker: None,
            bytes_per_sec: 0,
        });
    }
    map.push(Piece {
        start: range.start,
        end: range.end,
        done: 0,
        worker: Some(worker),
        bytes_per_sec: 0,
    });
    if range.end < piece.end {
        map.push(Piece {
            start: range.end,
            end: piece.end,
            done: 0,
            worker: None,
            bytes_per_sec: 0,
        });
    }
    map.sort_by_key(|part| part.start);
    Ok(())
}

fn update_progress(
    map: &mut [Piece],
    slot: Option<&mut WorkerSlot>,
    id: WorkerId,
    len: u64,
    race: Option<&crate::planner::Race>,
) -> Option<Assignment> {
    let slot = slot?;
    let assignment = slot.active.as_mut()?;
    assignment.cursor = assignment
        .cursor
        .saturating_add(len)
        .min(assignment.range.end);
    assignment.bytes = assignment.bytes.saturating_add(len);
    let owner = race
        .filter(|race| id == race.second)
        .map_or(assignment.owner, |race| race.first);
    for piece in map.iter_mut().filter(|piece| piece.worker == Some(owner)) {
        piece.done = piece.done.max(
            assignment
                .cursor
                .saturating_sub(piece.start)
                .min(piece.end - piece.start),
        );
        piece.bytes_per_sec = assignment.speed();
    }
    if assignment.cursor == assignment.range.end {
        slot.active.take()
    } else {
        None
    }
}

fn free_speed(speeds: &[u64]) -> u64 {
    if speeds.is_empty() {
        return 0;
    }
    let total = speeds.iter().map(|speed| u128::from(*speed)).sum::<u128>();
    (total / speeds.len() as u128).min(u128::from(u64::MAX)) as u64
}

fn remove_owned(map: &mut Vec<Piece>, worker: WorkerId) {
    map.retain(|piece| piece.worker != Some(worker));
}

fn stop_workers(workers: &mut BTreeMap<WorkerId, WorkerSlot>) {
    for worker in workers.values_mut() {
        worker.draining = true;
        worker.stop.send_replace(true);
        worker.drain.send_replace(true);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        AutoTuner, PoolConfig, WorkerSlot, active_count, capped_request, desired_count,
        drain_workers_to, initial_prefix, is_refusal, is_server_busy, minimum_take, missing_pieces,
        mpsc, prefix_take, remember_slowdown, seed_range_size, should_continue, wait_for_tuning,
        watch,
    };
    use crate::{
        hosts::{HostLimits, HostLimitsMemory},
        planner::{DEFAULT_MIN_SPLIT, Piece, WorkerId},
        resume::SavedPiece,
        worker::{
            DEFAULT_CONNECTIONS_PER_FILE, DEFAULT_RANGE_REQUEST_SIZE, MAX_CONNECTIONS_PER_FILE,
        },
    };
    use std::collections::BTreeMap;

    fn worker_slot(draining: bool) -> WorkerSlot {
        let (jobs, _) = mpsc::channel(1);
        let (stop, _) = watch::channel(false);
        let (drain, _) = watch::channel(false);
        WorkerSlot {
            jobs,
            stop,
            drain,
            task: tokio::spawn(async {}),
            active: None,
            draining,
        }
    }

    #[tokio::test]
    async fn slowdown_is_remembered_only_for_an_unruled_host() {
        let limits = HostLimitsMemory::default();
        remember_slowdown(Some("a.com"), Some(&limits), None, 8, 4).await;
        assert_eq!(limits.get("a.com").await, Some(7));
        remember_slowdown(Some("same.com"), Some(&limits), None, 8, 8).await;
        remember_slowdown(Some("ruled.com"), Some(&limits), Some(4), 8, 4).await;
        remember_slowdown(None, Some(&limits), None, 8, 4).await;
        remember_slowdown(Some("no-store.com"), None, None, 8, 4).await;
        assert_eq!(limits.get("same.com").await, None);
        assert_eq!(limits.get("ruled.com").await, None);
        assert_eq!(limits.get("no-store.com").await, None);
    }

    #[test]
    fn default_config_uses_eight_connections_and_the_planner_split() {
        let config = PoolConfig::default();
        assert_eq!(config.default_connections, DEFAULT_CONNECTIONS_PER_FILE);
        assert!(config.auto_tuning);
        assert_eq!(config.auto_start_connections, DEFAULT_CONNECTIONS_PER_FILE);
        assert_eq!(config.max_connections, MAX_CONNECTIONS_PER_FILE);
        assert_eq!(config.step_interval, std::time::Duration::from_secs(3));
        assert_eq!(config.refusal_pause, std::time::Duration::from_secs(60));
        assert_eq!(config.growth_threshold_percent, 10);
        assert_eq!(config.min_split, DEFAULT_MIN_SPLIT);
        assert_eq!(config.range_request_size, DEFAULT_RANGE_REQUEST_SIZE);
    }

    #[tokio::test]
    async fn draining_skips_workers_already_marked_and_marks_only_the_needed_workers() {
        let mut workers = BTreeMap::from([
            (WorkerId(0), worker_slot(false)),
            (WorkerId(1), worker_slot(false)),
            (WorkerId(2), worker_slot(true)),
        ]);
        drain_workers_to(1, &mut workers);

        assert_eq!(active_count(&workers), 1);
        assert!(!workers[&WorkerId(0)].draining);
        assert!(workers[&WorkerId(1)].draining);
        assert!(workers[&WorkerId(2)].draining);
    }

    #[test]
    fn the_pool_keeps_running_for_workers_or_an_active_automatic_tuner() {
        assert!(should_continue(None, 1, false));
        assert!(should_continue(None, 0, true));
        assert!(!should_continue(None, 0, false));
        assert!(!should_continue(Some(super::PoolEnd::Complete), 1, true));
    }

    #[test]
    fn configured_worker_count_accepts_the_bounds_and_denies_values_outside_them() {
        assert_eq!(desired_count(Some(1), PoolConfig::default()).unwrap(), 1);
        assert_eq!(
            desired_count(Some(MAX_CONNECTIONS_PER_FILE), PoolConfig::default()).unwrap(),
            MAX_CONNECTIONS_PER_FILE
        );
        for count in [0, MAX_CONNECTIONS_PER_FILE + 1] {
            let error = desired_count(Some(count), PoolConfig::default()).unwrap_err();
            assert!(matches!(
                error,
                crate::source::SourceError::Permanent(ref failure)
                    if failure.code == "core.connections"
            ));
        }
    }

    #[test]
    fn automatic_count_uses_the_configured_start_and_off_uses_the_fixed_default() {
        let config = PoolConfig::default();
        assert_eq!(
            desired_count(None, config).unwrap(),
            DEFAULT_CONNECTIONS_PER_FILE
        );
        assert_eq!(
            desired_count(
                None,
                PoolConfig {
                    auto_tuning: false,
                    ..config
                }
            )
            .unwrap(),
            DEFAULT_CONNECTIONS_PER_FILE
        );
        assert_eq!(
            desired_count(
                None,
                PoolConfig {
                    auto_start_connections: 7,
                    max_connections: 9,
                    ..config
                }
            )
            .unwrap(),
            7
        );
    }

    #[test]
    fn explicit_counts_win_over_the_automatic_limit() {
        assert_eq!(
            desired_count(
                Some(MAX_CONNECTIONS_PER_FILE),
                PoolConfig {
                    max_connections: 4,
                    ..PoolConfig::default()
                }
            )
            .unwrap(),
            MAX_CONNECTIONS_PER_FILE
        );
    }

    #[test]
    fn resize_requests_stay_below_a_host_limit_only_when_one_is_set() {
        let config = PoolConfig {
            max_connections: 8,
            ..PoolConfig::default()
        };
        assert_eq!(capped_request(Some(12), config, true), Some(8));
        assert_eq!(capped_request(Some(12), config, false), Some(12));
        assert_eq!(capped_request(None, config, true), None);
    }

    #[test]
    fn a_refusal_lowers_the_count_and_pauses_new_growth_until_the_configured_time() {
        let config = PoolConfig::default();
        let now = std::time::Instant::now();
        let mut tuner = AutoTuner::new();
        assert!(!tuner.is_paused(now));
        let lowered = tuner.refused(12, now, config);
        assert_eq!(lowered, 11);
        assert!(tuner.is_paused(now + std::time::Duration::from_secs(59)));
        assert_eq!(
            tuner.next(lowered, now + std::time::Duration::from_secs(3), config),
            11
        );
        let resumed = tuner.next(lowered, now + std::time::Duration::from_secs(61), config);
        assert!(resumed > lowered);
        assert!(!tuner.is_paused(now + std::time::Duration::from_secs(61)));
    }

    #[test]
    fn permanent_refusals_are_adaptive_and_transient_responses_are_remembered() {
        assert!(is_refusal(&super::permanent("source.refused")));
        assert!(!is_refusal(&super::permanent("source.busy")));
        assert!(!is_refusal(&crate::source::SourceError::Transient {
            reason: crate::source::TransientReason::Interrupted,
            retry_after_secs: Some(3),
        }));
        assert!(!is_refusal(&crate::source::SourceError::Changed));
        assert!(!is_refusal(&crate::source::SourceError::AuthRequired));
        assert!(is_server_busy(&crate::source::SourceError::Transient {
            reason: crate::source::TransientReason::ServerBusy,
            retry_after_secs: None,
        }));
        assert!(!is_server_busy(&crate::source::SourceError::Transient {
            reason: crate::source::TransientReason::Interrupted,
            retry_after_secs: None,
        }));
        assert!(!is_server_busy(&crate::source::SourceError::Changed));
    }

    #[test]
    fn automatic_history_is_bounded_and_byte_windows_are_counted() {
        let config = PoolConfig {
            max_connections: 4,
            ..PoolConfig::default()
        };
        let mut tuner = AutoTuner::new();
        let start = std::time::Instant::now();
        for sample in 1..=70 {
            tuner.note_bytes(100);
            tuner.next(4, start + std::time::Duration::from_secs(sample), config);
        }
        assert_eq!(tuner.history.len(), 64);
        assert_eq!(tuner.window_bytes, 0);
    }

    #[tokio::test]
    async fn a_due_tuning_window_does_not_wait_again() {
        let tuner = AutoTuner::new();
        wait_for_tuning(&tuner, std::time::Duration::ZERO).await;
    }

    #[test]
    fn invalid_pool_defaults_and_range_sizes_are_denied() {
        let config = PoolConfig::default();
        let invalid = [
            PoolConfig {
                default_connections: 0,
                ..config
            },
            PoolConfig {
                default_connections: MAX_CONNECTIONS_PER_FILE + 1,
                ..config
            },
            PoolConfig {
                min_split: 0,
                ..config
            },
            PoolConfig {
                range_request_size: 0,
                ..config
            },
            PoolConfig {
                max_connections: 0,
                ..config
            },
            PoolConfig {
                auto_start_connections: config.max_connections + 1,
                ..config
            },
            PoolConfig {
                auto_start_connections: 0,
                ..config
            },
            PoolConfig {
                step_interval: std::time::Duration::ZERO,
                ..config
            },
        ];
        for config in invalid {
            let error = config.validate(None).unwrap_err();
            assert!(matches!(
                error,
                crate::source::SourceError::Permanent(ref failure)
                    if failure.code == "core.connections"
            ));
        }
        assert!(config.validate(None).is_ok());
        let error = config
            .validate(Some(MAX_CONNECTIONS_PER_FILE + 1))
            .unwrap_err();
        assert!(matches!(
            error,
            crate::source::SourceError::Permanent(ref failure)
                if failure.code == "core.connections"
        ));
    }

    #[test]
    fn missing_piece_ranges_skip_saved_bytes_and_completed_pieces() {
        let saved = [
            SavedPiece {
                start: 0,
                end: 10,
                done: 4,
            },
            SavedPiece {
                start: 10,
                end: 20,
                done: 10,
            },
        ];
        let missing = missing_pieces(&saved);
        assert_eq!(missing.len(), 1);
        assert_eq!((missing[0].start, missing[0].end), (4, 10));
        assert!(missing_pieces(&[]).is_empty());
    }

    #[test]
    fn planner_takes_are_at_least_the_configured_minimum_when_the_piece_allows_it() {
        let map = vec![Piece {
            start: 10,
            end: 100,
            done: 0,
            worker: None,
            bytes_per_sec: 0,
        }];
        assert_eq!(minimum_take(&map, 99..100, 20), 80..100);
        assert_eq!(minimum_take(&map, 20..50, 20), 20..50);
        assert_eq!(prefix_take(&map, 80..100), 10..30);
        let short = vec![Piece {
            end: 15,
            ..map[0].clone()
        }];
        assert_eq!(minimum_take(&short, 12..15, 20), 10..15);
        assert_eq!(prefix_take(&[], 12..15), 12..15);
    }

    #[test]
    fn seed_ranges_use_the_configured_request_size_then_share_remaining_bytes() {
        let config = PoolConfig {
            default_connections: 8,
            min_split: 1,
            range_request_size: 64,
            ..PoolConfig::default()
        };
        let map = vec![Piece {
            start: 0,
            end: 200,
            done: 0,
            worker: None,
            bytes_per_sec: 0,
        }];
        assert_eq!(seed_range_size(&map, config, 8, 8), 64);
        let remaining = vec![Piece {
            start: 64,
            ..map[0].clone()
        }];
        assert_eq!(seed_range_size(&remaining, config, 7, 8), 20);
        assert_eq!(initial_prefix(&remaining, 20), Some(64..84));

        let bounded = PoolConfig {
            min_split: 32,
            ..config
        };
        assert_eq!(seed_range_size(&remaining, bounded, 7, 8), 32);
    }
}
