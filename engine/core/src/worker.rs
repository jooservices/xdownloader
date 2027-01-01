//! Coordinates overlapping workers so one completed range wins and its peer is stopped.

mod connections;
mod pool;
pub use connections::{
    AttemptClock, DEFAULT_CONNECTIONS_PER_FILE, DEFAULT_RANGE_REQUEST_SIZE, MAX_CHUNK_BYTES,
    MAX_CONNECTIONS_PER_FILE, MIN_CONNECTIONS_PER_FILE, Worker,
};
pub use pool::{ConnectionPool, PoolConfig, PoolEnd, PoolJob, PoolResult};

use crate::planner::{Piece, Race, RacePolicy, WorkerId, next_race};
use crate::writer::Writer;
use std::future::Future;

/// The worker that completed first and the worker whose future was dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RaceOutcome {
    /// The completed worker.
    pub winner: WorkerId,
    /// The worker that lost the race.
    pub loser: WorkerId,
}

/// The first successful worker result and the worker that was cancelled.
#[derive(Debug, PartialEq, Eq)]
pub struct RaceWinner<T> {
    /// The completed worker and the worker that was cancelled.
    pub outcome: RaceOutcome,
    /// The result produced by the completed worker.
    pub value: T,
}

/// Tracks the single race that may be active in a download.
#[derive(Debug, Default)]
pub struct RaceCoordinator {
    active: Option<Race>,
}

impl RaceCoordinator {
    /// Plans a race only when this download has no race in progress.
    pub fn plan(
        &self,
        pieces: &[Piece],
        free_speed: u64,
        min_split: u64,
        policy: RacePolicy,
        second: WorkerId,
    ) -> Option<Race> {
        if self.active.is_some() {
            return None;
        }
        next_race(pieces, free_speed, min_split, policy, second)
    }

    /// Starts a race unless another one is already active or the range and workers are invalid.
    pub fn start(&mut self, race: Race) -> Result<(), Race> {
        if self.active.is_some() || race.range.start >= race.range.end || race.first == race.second
        {
            return Err(race);
        }
        self.active = Some(race);
        Ok(())
    }

    /// The race that is currently active, if any.
    pub fn active(&self) -> Option<&Race> {
        self.active.as_ref()
    }

    /// Resolves a completed race and advances the writer so late loser chunks are discarded.
    pub fn finish(&mut self, winner: WorkerId, writer: &mut Writer) -> Option<RaceOutcome> {
        let outcome = self.resolve(winner)?;
        writer.advance_attempt();
        Some(outcome)
    }

    /// Resolves a race and advances the shared worker attempt before advancing the writer. The
    /// loser must be stopped first; all other workers then tag their next chunks with the new
    /// attempt, which the writer accepts both before and after its own advance.
    pub fn finish_with_attempts(
        &mut self,
        winner: WorkerId,
        writer: &mut Writer,
        attempts: &AttemptClock,
    ) -> Option<RaceOutcome> {
        let outcome = self.resolve(winner)?;
        attempts.advance();
        writer.advance_attempt();
        Some(outcome)
    }

    fn resolve(&mut self, winner: WorkerId) -> Option<RaceOutcome> {
        let race = self.active.as_ref()?;
        let loser = if winner == race.first {
            race.second
        } else if winner == race.second {
            race.first
        } else {
            return None;
        };
        self.active = None;
        Some(RaceOutcome { winner, loser })
    }
}

/// Waits for the first successful completion and drops the other worker's future.
///
/// A failed worker does not win while its peer is still running. When both workers fail, their
/// errors are returned in the same order as `race.first` and `race.second`.
pub async fn first_success<T, E, F, G>(
    race: Race,
    first: F,
    second: G,
) -> Result<RaceWinner<T>, (E, E)>
where
    F: Future<Output = Result<T, E>>,
    G: Future<Output = Result<T, E>>,
{
    tokio::pin!(first);
    tokio::pin!(second);
    let mut first_error = None;
    let mut second_error = None;
    loop {
        tokio::select! {
            result = &mut first, if first_error.is_none() => match result {
                Ok(value) => return Ok(winner(race.first, race.second, value)),
                Err(error) => first_error = Some(error),
            },
            result = &mut second, if second_error.is_none() => match result {
                Ok(value) => return Ok(winner(race.second, race.first, value)),
                Err(error) => second_error = Some(error),
            },
        }
        match (first_error.take(), second_error.take()) {
            (Some(first), Some(second)) => return Err((first, second)),
            (first, second) => {
                first_error = first;
                second_error = second;
            }
        }
    }
}

fn winner<T>(winner: WorkerId, loser: WorkerId, value: T) -> RaceWinner<T> {
    RaceWinner {
        outcome: RaceOutcome { winner, loser },
        value,
    }
}

#[cfg(test)]
mod tests {
    use super::{RaceCoordinator, first_success};
    use crate::planner::{Piece, Race, RacePolicy, WorkerId};
    use crate::worker::AttemptClock;
    use crate::{
        control::Failure,
        files::FileHandle,
        resume::SavedPiece,
        writer::{Chunk, Writer},
    };
    use async_trait::async_trait;
    use bytes::Bytes;
    use std::ops::Range;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    #[derive(Clone, Default)]
    struct FakeServer(Arc<Mutex<Vec<Range<u64>>>>);

    impl FakeServer {
        fn request(&self, range: Range<u64>) {
            self.0.lock().unwrap().push(range);
        }

        fn ranges(&self) -> Vec<Range<u64>> {
            self.0.lock().unwrap().clone()
        }
    }

    #[derive(Clone)]
    struct FakeFile(Arc<Mutex<Vec<u8>>>);

    impl FakeFile {
        fn new(size: usize) -> Self {
            Self(Arc::new(Mutex::new(vec![0; size])))
        }

        fn len(&self) -> usize {
            self.0.lock().unwrap().len()
        }
    }

    #[async_trait]
    impl FileHandle for FakeFile {
        async fn write_at(&self, offset: u64, data: Bytes) -> Result<(), Failure> {
            let start = usize::try_from(offset).map_err(|_| Failure::new("disk.io"))?;
            let end = start
                .checked_add(data.len())
                .ok_or_else(|| Failure::new("disk.io"))?;
            let mut file = self.0.lock().unwrap();
            if end > file.len() {
                return Err(Failure::new("disk.io"));
            }
            file[start..end].copy_from_slice(&data);
            Ok(())
        }

        async fn read_at(&self, offset: u64, len: u32) -> Result<Bytes, Failure> {
            let start = usize::try_from(offset).map_err(|_| Failure::new("disk.io"))?;
            let end = start
                .checked_add(len as usize)
                .ok_or_else(|| Failure::new("disk.io"))?;
            let file = self.0.lock().unwrap();
            let data = file
                .get(start..end)
                .ok_or_else(|| Failure::new("disk.io"))?;
            Ok(Bytes::copy_from_slice(data))
        }

        async fn sync(&self) -> Result<(), Failure> {
            Ok(())
        }
    }

    struct Cancelled(Arc<AtomicBool>);

    impl Drop for Cancelled {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    fn piece(start: u64, end: u64, done: u64, worker: u32, speed: u64) -> Piece {
        Piece {
            start,
            end,
            done,
            worker: Some(WorkerId(worker)),
            bytes_per_sec: speed,
        }
    }

    #[tokio::test]
    async fn the_fast_connection_finishes_the_last_part_and_stops_the_stalled_worker_ac1() {
        let pieces = (0..8)
            .map(|worker| {
                piece(
                    u64::from(worker) * 5_000_000,
                    u64::from(worker + 1) * 5_000_000,
                    if worker == 7 { 0 } else { 5_000_000 },
                    worker,
                    1_000_000,
                )
            })
            .collect::<Vec<_>>();
        let mut coordinator = RaceCoordinator::default();
        let race = coordinator
            .plan(&pieces, 10_000_000, 1, RacePolicy::default(), WorkerId(8))
            .expect("a free connection can race the slow final part");
        let server = FakeServer::default();
        let file = FakeFile::new(40_000_000);
        let mut writer = Writer::new(
            Box::new(file.clone()),
            0,
            pieces
                .iter()
                .map(|part| SavedPiece {
                    start: part.start,
                    end: part.end,
                    done: part.done,
                })
                .collect(),
        );
        let cancelled = Arc::new(AtomicBool::new(false));
        let started = Instant::now();
        let slow_server = server.clone();
        let slow_range = race.range.clone();
        let slow_cancelled = cancelled.clone();
        let slow = async move {
            let _guard = Cancelled(slow_cancelled);
            slow_server.request(slow_range);
            std::future::pending::<Result<Vec<u8>, ()>>().await
        };
        let quick_server = server.clone();
        let quick_range = race.range.clone();
        let quick = async move {
            quick_server.request(quick_range.clone());
            tokio::time::sleep(Duration::from_millis(10)).await;
            Ok(vec![0x5a; (quick_range.end - quick_range.start) as usize])
        };
        coordinator.start(race.clone()).unwrap();
        let completed = tokio::time::timeout(
            Duration::from_secs(3),
            first_success(race.clone(), slow, quick),
        )
        .await
        .expect("the faster request completes within the test budget")
        .unwrap();
        writer
            .write(Chunk {
                offset: race.range.start,
                data: Bytes::from(completed.value.clone()),
                attempt: 0,
            })
            .await
            .unwrap();
        let outcome = coordinator
            .finish(completed.outcome.winner, &mut writer)
            .unwrap();
        writer
            .write(Chunk {
                offset: race.range.start,
                data: Bytes::from(vec![0; 5_000_000]),
                attempt: 0,
            })
            .await
            .unwrap();
        let saved = writer.checkpoint().await.unwrap();
        assert_eq!(outcome.loser, WorkerId(7));
        assert_eq!(completed.value.len(), 5_000_000);
        assert_eq!(
            file.read_at(race.range.start, 5_000_000).await.unwrap(),
            Bytes::from(completed.value.clone())
        );
        assert!(saved.iter().all(|part| part.done == part.end - part.start));
        assert_eq!(file.len(), 40_000_000);
        assert_eq!(
            server.ranges(),
            [35_000_000..40_000_000, 35_000_000..40_000_000]
        );
        assert!(cancelled.load(Ordering::SeqCst));
        assert!(started.elapsed() < Duration::from_secs(3));
    }

    #[tokio::test]
    async fn a_failed_worker_does_not_cancel_its_peer() {
        let race = Race {
            range: 0..8,
            first: WorkerId(1),
            second: WorkerId(2),
        };
        let won = first_success(race.clone(), async { Err("first") }, async { Ok(9) })
            .await
            .unwrap();
        assert_eq!(won.outcome.winner, WorkerId(2));
        assert_eq!(won.value, 9);
        let failed = first_success(race, async { Err::<u8, _>("first") }, async {
            Err("second")
        })
        .await
        .unwrap_err();
        assert_eq!(failed, ("first", "second"));
    }

    #[test]
    fn only_one_race_can_be_active() {
        let race = Race {
            range: 10..20,
            first: WorkerId(1),
            second: WorkerId(2),
        };
        let mut coordinator = RaceCoordinator::default();
        coordinator.start(race.clone()).unwrap();
        assert_eq!(coordinator.active(), Some(&race));
        assert!(coordinator.start(race.clone()).is_err());
        assert!(
            coordinator
                .plan(&[], 1, 1, RacePolicy::default(), WorkerId(3))
                .is_none()
        );
        let file = FakeFile::new(30);
        let mut writer = Writer::new(Box::new(file), 0, vec![]);
        let attempts = AttemptClock::new(0);
        assert!(coordinator.finish(WorkerId(3), &mut writer).is_none());
        assert_eq!(
            coordinator
                .finish_with_attempts(WorkerId(2), &mut writer, &attempts)
                .unwrap()
                .loser,
            WorkerId(1)
        );
        assert_eq!(attempts.current(), 1);
        assert!(coordinator.active().is_none());
        assert!(
            coordinator
                .start(Race {
                    range: 20..20,
                    first: WorkerId(1),
                    second: WorkerId(2),
                })
                .is_err()
        );
        assert!(
            coordinator
                .start(Race {
                    range: 20..30,
                    first: WorkerId(1),
                    second: WorkerId(1),
                })
                .is_err()
        );
    }
}
