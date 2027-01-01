//! Owns the workers for one file, schedules disjoint ranges, and applies live resize requests.

use super::{
    AttemptClock, DEFAULT_CONNECTIONS_PER_FILE, DEFAULT_RANGE_REQUEST_SIZE, RaceCoordinator, Worker,
};
use crate::{
    control::{Failure, Stop},
    lane::Lane,
    planner::{self, Next, Piece, RacePolicy, WorkerId},
    resume::SavedPiece,
    source::{Item, Request, Source, SourceError, Transfer},
    supervisor::Report,
    transition::Signal,
    writer::{Chunk, Writer},
};
use std::{collections::BTreeMap, ops::Range, sync::Arc, time::Instant};
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinHandle;

const CHECKPOINT_BYTES: u64 = 64 * 1024 * 1024;
const CHECKPOINT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

/// Worker-pool inputs that the caller may tune.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolConfig {
    /// Used when the plan asks for automatic connection selection.
    pub default_connections: u16,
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
            min_split: planner::DEFAULT_MIN_SPLIT,
            range_request_size: DEFAULT_RANGE_REQUEST_SIZE,
            race_policy: RacePolicy::default(),
        }
    }
}

impl PoolConfig {
    fn validate(self) -> Result<(), SourceError> {
        if !(1..=super::MAX_CONNECTIONS_PER_FILE).contains(&self.default_connections)
            || self.min_split == 0
            || self.range_request_size == 0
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
}

/// Runs the workers that transfer one file.
pub struct ConnectionPool {
    config: PoolConfig,
}

impl ConnectionPool {
    /// Builds a pool. The default config uses eight connections and the planner default split.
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
        let PoolJob {
            source,
            request,
            item,
            lane,
            writer,
            pieces,
            resumable,
            progress,
        } = job;
        self.config.validate()?;
        let size = item.size.ok_or_else(|| permanent("source.size_unknown"))?;
        if !matches!(source.transfer(), Transfer::Ranged(_)) {
            return Err(permanent("source.unsupported"));
        }
        if size == 0
            || pieces
                .iter()
                .all(|piece| piece.done >= piece.end - piece.start)
        {
            return Ok(PoolResult {
                end: PoolEnd::Complete,
                resumable,
            });
        }

        let mut updates = report.connection_updates();
        let mut desired = desired_count(*updates.borrow(), self.config.default_connections)?;
        if !resumable {
            desired = 1;
        }
        let mut map = if resumable {
            missing_pieces(&pieces)
        } else {
            vec![Piece {
                start: 0,
                end: size,
                done: 0,
                worker: None,
                bytes_per_sec: 0,
            }]
        };
        let attempts = AttemptClock::new(report.attempt());
        let (events_tx, mut events_rx) = mpsc::channel(128);
        let mut workers = BTreeMap::new();
        let mut factory = WorkerFactory::new(
            source.clone(),
            request,
            item.clone(),
            lane,
            events_tx,
            attempts.clone(),
            if resumable {
                self.config.range_request_size
            } else {
                size
            },
        );
        let mut race = RaceCoordinator::default();
        let mut race_winner = None;
        let mut speed_samples = Vec::new();
        let mut ending = None;
        let mut failure = None;
        let mut checkpoint_bytes = 0_u64;
        let mut checkpoint_since = Instant::now();
        let mut watching_updates = true;
        let mut seed_workers = if resumable { desired } else { 0 };

        factory.spawn_to(desired, &mut workers);

        loop {
            if ending.is_none() {
                if resumable {
                    dispatch_planned(
                        &mut map,
                        &mut workers,
                        &mut race,
                        self.config,
                        free_speed(&speed_samples),
                        &mut seed_workers,
                    )
                    .await?;
                } else if let Some(id) = idle_worker(&workers)
                    && let Some(piece) = map.iter().find(|piece| piece.worker.is_none())
                {
                    let range = piece.start..piece.end;
                    claim(&mut map, range.clone(), id)?;
                    dispatch(&mut workers, id, range, id).await?;
                }

                if map.is_empty() && workers.values().all(|worker| worker.active.is_none()) {
                    ending = Some(PoolEnd::Complete);
                    stop_workers(&mut workers);
                }
            }
            if workers.is_empty() {
                break;
            }

            tokio::select! {
                () = stop.wait(), if ending.is_none() => {
                    ending = Some(PoolEnd::Stopped);
                    stop_workers(&mut workers);
                }
                changed = updates.changed(), if ending.is_none() && watching_updates && resumable => {
                    if changed.is_err() {
                        watching_updates = false;
                    } else {
                        desired = desired_count(*updates.borrow_and_update(), self.config.default_connections)?;
                        factory.resize(desired, &mut workers);
                    }
                }
                event = events_rx.recv() => {
                    let Some(event) = event else { break; };
                    match event {
                        WorkerEvent::Chunk { id, chunk } => {
                            let len = u64::try_from(chunk.data.len()).unwrap_or(u64::MAX);
                            if let Err(error) = writer.lock().await.write(chunk).await {
                                failure = Some(SourceError::Permanent(error));
                                ending = Some(PoolEnd::Stopped);
                                stop_workers(&mut workers);
                                continue;
                            }
                            if let Some(progress) = &progress {
                                let _ = progress.send(len).await;
                            }
                            checkpoint_bytes = checkpoint_bytes.saturating_add(len);
                            let active_race = race.active().cloned();
                            let just_finished = update_progress(
                                &mut map,
                                workers.get_mut(&id),
                                id,
                                len,
                                active_race.as_ref(),
                            );
                            if let Some(assignment) = just_finished {
                                let rate = assignment.speed();
                                if rate > 0 {
                                    speed_samples.push(rate);
                                }
                                if let Some(active_race) = active_race.filter(|active| {
                                    id == active.first || id == active.second
                                }) {
                                    let loser = if id == active_race.first {
                                        active_race.second
                                    } else {
                                        active_race.first
                                    };
                                    race_winner = Some(id);
                                    if let Some(worker) = workers.get_mut(&loser) {
                                        worker.draining = true;
                                        worker.stop.send_replace(true);
                                    }
                                } else {
                                    remove_owned(&mut map, id);
                                }
                            }
                            if checkpoint_bytes >= CHECKPOINT_BYTES
                                || checkpoint_since.elapsed() >= CHECKPOINT_INTERVAL
                            {
                                checkpoint_bytes = 0;
                                checkpoint_since = Instant::now();
                                report.signal(Signal::Checkpoint).await;
                            }
                        }
                        WorkerEvent::Ended { id, result } => {
                            let Some(mut worker) = workers.remove(&id) else { continue; };
                            let ended_assignment = worker.active.take();
                            let _ = worker.task.await;
                            if let Some(active_race) = race.active().cloned() {
                                if id == active_race.second {
                                    let winner = race_winner.unwrap_or(active_race.first);
                                    let mut live = writer.lock().await;
                                    let _ = race.finish_with_attempts(winner, &mut live, &attempts);
                                    drop(live);
                                    if race_winner.is_some() {
                                        remove_owned(&mut map, active_race.first);
                                    }
                                    race_winner = None;
                                } else if id == active_race.first && race_winner.is_none() {
                                    let mut live = writer.lock().await;
                                    let _ = race.finish_with_attempts(active_race.second, &mut live, &attempts);
                                    drop(live);
                                    remove_owned(&mut map, active_race.first);
                                }
                            }
                            if race.active().is_none()
                                && race_winner.is_none()
                                && let Some(assignment) = ended_assignment
                                && assignment.cursor < assignment.range.end
                                && failure.is_none()
                            {
                                remove_owned(&mut map, assignment.owner);
                                map.push(Piece {
                                    start: assignment.cursor,
                                    end: assignment.range.end,
                                    done: 0,
                                    worker: None,
                                    bytes_per_sec: 0,
                                });
                                map.sort_by_key(|piece| piece.start);
                            }
                            if let Err(error) = result
                                && failure.is_none()
                            {
                                failure = Some(error);
                                ending = Some(PoolEnd::Stopped);
                                stop_workers(&mut workers);
                            }
                            if ending.is_none() {
                                factory.spawn_to(desired, &mut workers);
                            }
                        }
                    }
                }
            }
        }

        report.signal(Signal::Checkpoint).await;
        if let Some(failure) = failure {
            return Err(failure);
        }
        Ok(PoolResult {
            end: ending.unwrap_or(PoolEnd::Complete),
            resumable,
        })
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

fn permanent(code: &str) -> SourceError {
    SourceError::Permanent(Failure::new(code))
}

fn desired_count(requested: Option<u16>, default: u16) -> Result<u16, SourceError> {
    let count = requested.unwrap_or(default);
    if !(super::MIN_CONNECTIONS_PER_FILE..=super::MAX_CONNECTIONS_PER_FILE).contains(&count) {
        return Err(permanent("core.connections"));
    }
    Ok(count)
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
        self.spawn_to(desired, workers);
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
                    *seed_workers -= 1;
                    initial_prefix(map, config.min_split).unwrap_or(range)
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

fn initial_prefix(map: &[Piece], min_split: u64) -> Option<Range<u64>> {
    map.iter()
        .find(|piece| piece.worker.is_none() && piece.start < piece.end)
        .map(|piece| piece.start..piece.start.saturating_add(min_split).min(piece.end))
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
    use super::{PoolConfig, desired_count, minimum_take, missing_pieces};
    use crate::{
        planner::{DEFAULT_MIN_SPLIT, Piece},
        resume::SavedPiece,
        worker::{
            DEFAULT_CONNECTIONS_PER_FILE, DEFAULT_RANGE_REQUEST_SIZE, MAX_CONNECTIONS_PER_FILE,
        },
    };

    #[test]
    fn default_config_uses_eight_connections_and_the_planner_split() {
        let config = PoolConfig::default();
        assert_eq!(config.default_connections, DEFAULT_CONNECTIONS_PER_FILE);
        assert_eq!(config.min_split, DEFAULT_MIN_SPLIT);
        assert_eq!(config.range_request_size, DEFAULT_RANGE_REQUEST_SIZE);
    }

    #[test]
    fn configured_worker_count_accepts_the_bounds_and_denies_values_outside_them() {
        assert_eq!(
            desired_count(None, DEFAULT_CONNECTIONS_PER_FILE).unwrap(),
            8
        );
        assert_eq!(desired_count(Some(1), 8).unwrap(), 1);
        assert_eq!(
            desired_count(Some(MAX_CONNECTIONS_PER_FILE), 8).unwrap(),
            MAX_CONNECTIONS_PER_FILE
        );
        for count in [0, MAX_CONNECTIONS_PER_FILE + 1] {
            let error = desired_count(Some(count), 8).unwrap_err();
            assert!(matches!(
                error,
                crate::source::SourceError::Permanent(ref failure)
                    if failure.code == "core.connections"
            ));
        }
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
        ];
        for config in invalid {
            let error = config.validate().unwrap_err();
            assert!(matches!(
                error,
                crate::source::SourceError::Permanent(ref failure)
                    if failure.code == "core.connections"
            ));
        }
        assert!(config.validate().is_ok());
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
        let short = vec![Piece {
            end: 15,
            ..map[0].clone()
        }];
        assert_eq!(minimum_take(&short, 12..15, 20), 10..15);
    }
}
