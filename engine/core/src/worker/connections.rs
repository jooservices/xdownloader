//! Reads assigned ranges and sends bounded chunks to the writer.

use crate::{
    control::{Failure, Stop},
    lane::Lane,
    planner::WorkerId,
    source::{
        ByteStream, Item, RangedSource, Request, Source, SourceError, Transfer, TransientReason,
    },
    writer::Chunk,
};
use bytes::Bytes;
use std::{
    future::poll_fn,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};
use tokio::sync::{mpsc, watch};

/// The initial connection count before automatic selection adjusts it.
pub const DEFAULT_CONNECTIONS_PER_FILE: u16 = 8;
/// The most connections that may be used for one file.
pub const MAX_CONNECTIONS_PER_FILE: u16 = 32;
/// The least number of connections that may be used for one file.
pub const MIN_CONNECTIONS_PER_FILE: u16 = 1;
/// The largest chunk sent to the writer.
pub const MAX_CHUNK_BYTES: usize = 256 * 1024;
/// The largest source range request opened by a worker by default.
pub const DEFAULT_RANGE_REQUEST_SIZE: u64 = 64 * 1024 * 1024;

/// The attempt number shared by all live workers of one download.
#[derive(Clone)]
pub struct AttemptClock(Arc<AtomicU32>);

impl AttemptClock {
    /// Starts all workers at `attempt`.
    pub fn new(attempt: u32) -> Self {
        Self(Arc::new(AtomicU32::new(attempt)))
    }

    /// The attempt number current workers use for their next chunk.
    pub fn current(&self) -> u32 {
        self.0.load(Ordering::SeqCst)
    }

    /// Advances the attempt after the writer advances, so every live worker tags later chunks
    /// with the attempt the writer accepts.
    pub fn advance(&self) -> u32 {
        let mut current = self.current();
        loop {
            let next = current.saturating_add(1);
            match self
                .0
                .compare_exchange(current, next, Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return next,
                Err(actual) => current = actual,
            }
        }
    }
}

/// One ranged worker. The planner assigns its ranges through `jobs`.
pub struct Worker {
    id: WorkerId,
    attempt: u32,
    attempts: AttemptClock,
    request: Request,
    range_size: u64,
    drain: Option<watch::Receiver<bool>>,
}

impl Worker {
    /// Makes a worker for one id and attempt.
    pub fn new(id: WorkerId, attempt: u32) -> Self {
        Self {
            id,
            attempt,
            attempts: AttemptClock::new(attempt),
            request: Request::default(),
            range_size: MAX_CHUNK_BYTES as u64,
            drain: None,
        }
    }

    /// Sets the request sent to the ranged source for each assigned range.
    pub fn with_request(mut self, request: Request) -> Self {
        self.request = request;
        self
    }

    /// Sets the largest range request this worker opens at one time.
    pub fn with_range_size(mut self, range_size: u64) -> Self {
        self.range_size = range_size.max(1);
        self
    }

    /// Finishes the current bounded range before leaving when the pool is shrinking.
    pub fn with_drain(mut self, drain: watch::Receiver<bool>) -> Self {
        self.drain = Some(drain);
        self
    }

    /// Makes a worker that shares attempt changes with its peers.
    pub fn with_attempt_clock(id: WorkerId, attempts: AttemptClock) -> Self {
        Self {
            id,
            attempt: attempts.current(),
            attempts,
            request: Request::default(),
            range_size: MAX_CHUNK_BYTES as u64,
            drain: None,
        }
    }

    /// Reads assigned ranges and sends chunks of at most [`MAX_CHUNK_BYTES`] bytes. External stops
    /// interrupt a stalled read; pool drains finish the current bounded range before ending.
    ///
    /// `request` is explicit because a ranged source needs the full request contract when it opens
    /// each range.
    pub async fn run(
        mut self,
        source: Arc<dyn Source>,
        item: Item,
        lane: Arc<dyn Lane>,
        mut jobs: mpsc::Receiver<Range<u64>>,
        out: mpsc::Sender<Chunk>,
        mut stop: Stop,
    ) -> Result<(), SourceError> {
        tracing::debug!(worker = self.id.0, attempt = self.attempt, "worker started");
        let Transfer::Ranged(ranged) = source.transfer() else {
            return Err(SourceError::Permanent(Failure::new("source.unsupported")));
        };
        while let Some(range) = next_job(&mut jobs, &mut stop, &mut self.drain).await {
            if !self
                .read_job(ranged, &item, lane.as_ref(), range, &out, &mut stop)
                .await?
            {
                return Ok(());
            }
        }
        Ok(())
    }

    async fn read_job(
        &mut self,
        ranged: &dyn RangedSource,
        item: &Item,
        lane: &dyn Lane,
        range: Range<u64>,
        out: &mpsc::Sender<Chunk>,
        stop: &mut Stop,
    ) -> Result<bool, SourceError> {
        let mut at = range.start;
        while at < range.end {
            let end = at.saturating_add(self.range_size).min(range.end);
            let current = at..end;
            if !self
                .read_request(ranged, item, lane, current.clone(), out, stop)
                .await?
            {
                return Ok(false);
            }
            at = end;
            if is_stopped(stop) || is_draining(&self.drain) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    async fn read_request(
        &self,
        ranged: &dyn RangedSource,
        item: &Item,
        lane: &dyn Lane,
        current: Range<u64>,
        out: &mpsc::Sender<Chunk>,
        stop: &mut Stop,
    ) -> Result<bool, SourceError> {
        let mut opened = ranged
            .open(&self.request, item, current.clone(), lane)
            .await?;
        if opened.start != current.start {
            return Err(SourceError::Permanent(Failure::new("source.no_ranges")));
        }
        read_range(&mut opened.stream, current, &self.attempts, out, stop).await
    }
}

async fn next_job(
    jobs: &mut mpsc::Receiver<Range<u64>>,
    stop: &mut Stop,
    drain: &mut Option<watch::Receiver<bool>>,
) -> Option<Range<u64>> {
    tokio::select! {
        range = jobs.recv() => range,
        () = stop.wait() => None,
        () = wait_for_drain(drain) => None,
    }
}

async fn wait_for_drain(drain: &mut Option<watch::Receiver<bool>>) {
    match drain {
        Some(receiver) if !*receiver.borrow() => {
            let _ = receiver.wait_for(|draining| *draining).await;
        }
        Some(_) => {}
        None => std::future::pending().await,
    }
}

fn is_draining(drain: &Option<watch::Receiver<bool>>) -> bool {
    drain.as_ref().is_some_and(|receiver| *receiver.borrow())
}

async fn read_range(
    stream: &mut ByteStream,
    range: Range<u64>,
    attempts: &AttemptClock,
    out: &mpsc::Sender<Chunk>,
    stop: &mut Stop,
) -> Result<bool, SourceError> {
    let mut at = range.start;
    while at < range.end {
        let Some(data) = next(stream, stop).await else {
            return if is_stopped(stop) {
                Ok(false)
            } else {
                Err(SourceError::Transient {
                    reason: TransientReason::Interrupted,
                    retry_after_secs: None,
                })
            };
        };
        let data = data?;
        let room = usize::try_from(range.end - at).unwrap_or(usize::MAX);
        let data = data.slice(..data.len().min(room));
        let count = data.len() as u64;
        send_chunks(at, data, attempts, out).await?;
        at += count;
    }
    Ok(true)
}

async fn send_chunks(
    offset: u64,
    data: Bytes,
    attempts: &AttemptClock,
    out: &mpsc::Sender<Chunk>,
) -> Result<(), SourceError> {
    for start in (0..data.len()).step_by(MAX_CHUNK_BYTES) {
        let end = (start + MAX_CHUNK_BYTES).min(data.len());
        if out
            .send(Chunk {
                offset: offset + start as u64,
                data: data.slice(start..end),
                attempt: attempts.current(),
            })
            .await
            .is_err()
        {
            return Err(SourceError::Transient {
                reason: TransientReason::Interrupted,
                retry_after_secs: None,
            });
        }
    }
    Ok(())
}

async fn next(stream: &mut ByteStream, stop: &mut Stop) -> Option<Result<Bytes, SourceError>> {
    tokio::select! {
        data = poll_fn(|context| stream.as_mut().poll_next(context)) => data,
        () = stop.wait() => None,
    }
}

fn is_stopped(stop: &Stop) -> bool {
    *stop.0.borrow() || stop.0.has_changed().is_err()
}

#[cfg(test)]
mod tests {
    use super::{
        AttemptClock, DEFAULT_CONNECTIONS_PER_FILE, MAX_CHUNK_BYTES, MAX_CONNECTIONS_PER_FILE,
        Worker,
    };
    use crate::{
        control::{Failure, Stop},
        lane::{Endpoint, Lane, LaneError, Stream as Connection},
        planner::WorkerId,
        source::{
            ByteStream, Fit, Item, Opened, Probe, RangedSource, Request, Source, SourceError,
            Transfer,
        },
        writer::Chunk,
    };
    use async_trait::async_trait;
    use bytes::Bytes;
    use futures_core::Stream;
    use std::{
        ops::Range,
        pin::Pin,
        sync::{Arc, Mutex},
        task::{Context, Poll},
    };
    use tokio::sync::{mpsc, watch};

    struct Once(Option<Bytes>);

    impl Stream for Once {
        type Item = Result<Bytes, SourceError>;

        fn poll_next(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.0.take().map(Ok))
        }
    }

    struct Hanging;

    impl Stream for Hanging {
        type Item = Result<Bytes, SourceError>;

        fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Pending
        }
    }

    #[derive(Clone, Default)]
    struct TestLane;

    #[async_trait]
    impl Lane for TestLane {
        fn id(&self) -> &str {
            "test"
        }

        async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
            Ok(None)
        }

        async fn connect(&self, _: &Endpoint) -> Result<Box<dyn Connection>, LaneError> {
            Err(LaneError::Unreachable)
        }
    }

    struct TestSource {
        requested: Arc<Mutex<Vec<Range<u64>>>>,
        ignore_range: bool,
        bytes: Bytes,
        hang: bool,
        stop_on_open: Option<watch::Sender<bool>>,
    }

    #[async_trait]
    impl Source for TestSource {
        fn id(&self) -> &str {
            "test"
        }

        fn fit(&self, _: &Request) -> Fit {
            Fit::Exact
        }

        async fn probe(&self, _: &Request, _: &dyn Lane) -> Result<Probe, SourceError> {
            Ok(Probe {
                items: vec![item()],
                resumable: true,
            })
        }

        fn transfer(&self) -> Transfer<'_> {
            Transfer::Ranged(self)
        }
    }

    type RequestLog = Arc<Mutex<Vec<Range<u64>>>>;

    #[async_trait]
    impl RangedSource for TestSource {
        async fn open(
            &self,
            _: &Request,
            _: &Item,
            range: Range<u64>,
            _: &dyn Lane,
        ) -> Result<Opened, SourceError> {
            self.requested.lock().unwrap().push(range.clone());
            if let Some(stop) = &self.stop_on_open {
                stop.send_replace(true);
            }
            let stream: ByteStream = if self.hang {
                Box::pin(Hanging)
            } else {
                Box::pin(Once(Some(self.bytes.clone())))
            };
            Ok(Opened {
                stream,
                start: if self.ignore_range { 0 } else { range.start },
                size: Some(self.bytes.len() as u64),
                validator: None,
            })
        }
    }

    fn item() -> Item {
        Item {
            name: "file.bin".into(),
            size: Some(1024 * 1024),
            validator: None,
            modified: None,
            content_type: None,
            digests: vec![],
            mirrors: vec![],
        }
    }

    fn source(bytes: Bytes) -> (Arc<dyn Source>, RequestLog) {
        let requested = Arc::new(Mutex::new(Vec::new()));
        (
            Arc::new(TestSource {
                requested: requested.clone(),
                ignore_range: false,
                bytes,
                hang: false,
                stop_on_open: None,
            }),
            requested,
        )
    }

    fn chunk_data(chunks: &[Chunk]) -> Vec<u8> {
        chunks
            .iter()
            .flat_map(|chunk| chunk.data.iter().copied())
            .collect()
    }

    /// AC1: workers send bounded chunks with their attempt and exact offsets.
    #[tokio::test]
    async fn ac1_workers_send_bounded_chunks_with_their_attempt_and_exact_offsets() {
        assert_eq!(DEFAULT_CONNECTIONS_PER_FILE, 8);
        assert_eq!(MAX_CONNECTIONS_PER_FILE, 32);
        let count = MAX_CHUNK_BYTES * 2 + 19;
        let data = Bytes::from(vec![7; count]);
        let (source, requests) = source(data.clone());
        let (jobs_tx, jobs_rx) = mpsc::channel(2);
        jobs_tx.send(0..count as u64).await.unwrap();
        drop(jobs_tx);
        let (out_tx, mut out_rx) = mpsc::channel(4);
        let (stop_sender, stop_receiver) = watch::channel(false);
        let stop = Stop(stop_receiver);

        Worker::new(WorkerId(3), 9)
            .run(source, item(), Arc::new(TestLane), jobs_rx, out_tx, stop)
            .await
            .unwrap();
        drop(stop_sender);
        let mut chunks = Vec::new();
        while let Some(chunk) = out_rx.recv().await {
            chunks.push(chunk);
        }

        assert_eq!(
            chunks
                .iter()
                .map(|chunk| chunk.data.len())
                .collect::<Vec<_>>(),
            [MAX_CHUNK_BYTES, MAX_CHUNK_BYTES, 19]
        );
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.data.len() <= MAX_CHUNK_BYTES)
        );
        assert!(chunks.iter().all(|chunk| chunk.attempt == 9));
        assert_eq!(
            chunks.iter().map(|chunk| chunk.offset).collect::<Vec<_>>(),
            [0, MAX_CHUNK_BYTES as u64, (MAX_CHUNK_BYTES * 2) as u64]
        );
        assert_eq!(chunk_data(&chunks), data);
        let requests = requests.lock().unwrap();
        assert_eq!(
            requests.as_slice(),
            [
                0..MAX_CHUNK_BYTES as u64,
                MAX_CHUNK_BYTES as u64..(MAX_CHUNK_BYTES * 2) as u64,
                (MAX_CHUNK_BYTES * 2) as u64..count as u64,
            ]
        );
    }

    /// AC2: a server that ignores a nonzero range is rejected after one request.
    #[tokio::test]
    async fn ac2_a_server_that_ignores_a_nonzero_range_is_rejected_after_one_request() {
        let requested = Arc::new(Mutex::new(Vec::new()));
        let source: Arc<dyn Source> = Arc::new(TestSource {
            requested: requested.clone(),
            ignore_range: true,
            bytes: Bytes::from_static(b"whole response"),
            hang: false,
            stop_on_open: None,
        });
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        jobs_tx.send(100..114).await.unwrap();
        drop(jobs_tx);
        let (out_tx, _out_rx) = mpsc::channel(1);
        let (_stop_sender, stop_receiver) = watch::channel(false);
        let stop = Stop(stop_receiver);

        let result = Worker::new(WorkerId(1), 0)
            .run(source, item(), Arc::new(TestLane), jobs_rx, out_tx, stop)
            .await;

        assert!(matches!(
            result,
            Err(SourceError::Permanent(Failure { code, .. })) if code == "source.no_ranges"
        ));
        let requests = requested.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].start, 100);
        assert_eq!(requests[0].end, 114);
    }

    /// AC1: a draining worker finishes the bounded read it is on and leaves the rest for the planner.
    #[tokio::test]
    async fn ac1_a_draining_worker_finishes_the_current_read_then_returns() {
        let count = MAX_CHUNK_BYTES * 3;
        let requested = Arc::new(Mutex::new(Vec::new()));
        let (stop_sender, stop_receiver) = watch::channel(false);
        let (drain_sender, drain_receiver) = watch::channel(false);
        let source: Arc<dyn Source> = Arc::new(TestSource {
            requested: requested.clone(),
            ignore_range: false,
            bytes: Bytes::from(vec![5; count]),
            hang: false,
            stop_on_open: Some(drain_sender.clone()),
        });
        let (jobs_tx, jobs_rx) = mpsc::channel(2);
        jobs_tx.send(0..count as u64).await.unwrap();
        jobs_tx
            .send(count as u64..(count * 2) as u64)
            .await
            .unwrap();
        drop(jobs_tx);
        let (out_tx, mut out_rx) = mpsc::channel(4);

        Worker::new(WorkerId(7), 2)
            .with_drain(drain_receiver)
            .run(
                source,
                item(),
                Arc::new(TestLane),
                jobs_rx,
                out_tx,
                Stop(stop_receiver),
            )
            .await
            .unwrap();

        let mut chunks = Vec::new();
        while let Some(chunk) = out_rx.recv().await {
            chunks.push(chunk);
        }
        assert_eq!(chunks.len(), 1);
        assert!(
            chunks
                .iter()
                .all(|chunk| chunk.data.len() == MAX_CHUNK_BYTES)
        );
        assert_eq!(
            chunks.iter().map(|chunk| chunk.offset).collect::<Vec<_>>(),
            [0]
        );
        assert_eq!(requested.lock().unwrap().len(), 1);
        drop(stop_sender);
        drop(drain_sender);
    }

    #[tokio::test]
    async fn ac1_external_stop_interrupts_a_stalled_current_read() {
        let requested = Arc::new(Mutex::new(Vec::new()));
        let (stop_sender, stop_receiver) = watch::channel(false);
        let source: Arc<dyn Source> = Arc::new(TestSource {
            requested: requested.clone(),
            ignore_range: false,
            bytes: Bytes::new(),
            hang: true,
            stop_on_open: Some(stop_sender.clone()),
        });
        let (jobs_tx, jobs_rx) = mpsc::channel(1);
        jobs_tx.send(0..1024).await.unwrap();
        drop(jobs_tx);
        let (out_tx, mut out_rx) = mpsc::channel(1);

        Worker::new(WorkerId(8), 3)
            .run(
                source,
                item(),
                Arc::new(TestLane),
                jobs_rx,
                out_tx,
                Stop(stop_receiver),
            )
            .await
            .unwrap();

        assert!(out_rx.recv().await.is_none());
        assert_eq!(requested.lock().unwrap().len(), 1);
        drop(stop_sender);
    }

    /// AC1: live workers use the new attempt after the writer advances.
    #[tokio::test]
    async fn ac1_live_workers_use_the_new_attempt_after_the_writer_advances() {
        let length = MAX_CHUNK_BYTES;
        let (first_source, _) = source(Bytes::from(vec![3; length]));
        let (second_source, _) = source(Bytes::from(vec![4; length]));
        let (first_jobs_tx, first_jobs_rx) = mpsc::channel(1);
        first_jobs_tx.send(0..length as u64).await.unwrap();
        let (second_jobs_tx, second_jobs_rx) = mpsc::channel(1);
        second_jobs_tx.send(0..length as u64).await.unwrap();
        let (first_out_tx, mut first_out_rx) = mpsc::channel(1);
        let (second_out_tx, mut second_out_rx) = mpsc::channel(1);
        let (stop_sender, stop_receiver) = watch::channel(false);
        let first_stop = Stop(stop_receiver.clone());
        let second_stop = Stop(stop_receiver);
        let attempts = AttemptClock::new(11);
        let first_worker = Worker::with_attempt_clock(WorkerId(2), attempts.clone())
            .with_request(Request::default());
        let second_worker = Worker::with_attempt_clock(WorkerId(3), attempts.clone())
            .with_request(Request::default());
        let first_task = tokio::spawn(first_worker.run(
            first_source,
            item(),
            Arc::new(TestLane),
            first_jobs_rx,
            first_out_tx,
            first_stop,
        ));
        let second_task = tokio::spawn(second_worker.run(
            second_source,
            item(),
            Arc::new(TestLane),
            second_jobs_rx,
            second_out_tx,
            second_stop,
        ));

        assert_eq!(first_out_rx.recv().await.unwrap().attempt, 11);
        assert_eq!(second_out_rx.recv().await.unwrap().attempt, 11);
        assert_eq!(attempts.advance(), 12);
        first_jobs_tx.send(0..length as u64).await.unwrap();
        second_jobs_tx.send(0..length as u64).await.unwrap();
        drop(first_jobs_tx);
        drop(second_jobs_tx);
        assert_eq!(first_out_rx.recv().await.unwrap().attempt, 12);
        assert_eq!(second_out_rx.recv().await.unwrap().attempt, 12);
        assert!(first_task.await.unwrap().is_ok());
        assert!(second_task.await.unwrap().is_ok());
        drop(stop_sender);
    }
}
