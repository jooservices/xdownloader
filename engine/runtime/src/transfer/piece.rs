//! Loads the parts of one file, one after the other: asks the source for a range, writes what comes
//! and tells the supervisor when the data on the disk may be marked.
use std::ops::Range;
use std::time::Duration;

use bytes::Bytes;
use futures_util::StreamExt;
use tokio::sync::Mutex;
use tokio::time::Instant;
use xd_api_kit::ProgressHub;
use xd_core::control::{Failure, Stop};
use xd_core::lane::Lane;
use xd_core::resume::SavedPiece;
use xd_core::source::{ByteStream, Item, RangedSource, Request, SourceError};
use xd_core::supervisor::Report;
use xd_core::transition::Signal;
use xd_core::writer::Chunk;

use super::Live;
use super::layout::PIECE;
use super::meter::Meter;

/// The mark is saved at least this often while data arrives.
const SAVE_EVERY: Duration = Duration::from_secs(2);

/// How a load of the parts ended.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Ended {
    /// Every part is on the disk.
    Done,
    /// The workers were told to end; what is written stays.
    Stopped,
}

/// The code a source error gets: a broken connection is `source.interrupted`, an answer that asks
/// to wait is `source.busy`.
pub(super) fn failure_of(error: SourceError) -> Failure {
    match error {
        SourceError::Transient {
            retry_after_secs: None,
        } => Failure::new("source.interrupted"),
        SourceError::Transient {
            retry_after_secs: Some(seconds),
        } => Failure::new("source.busy").with("retry_after", seconds),
        SourceError::Changed => Failure::new("source.changed"),
        SourceError::AuthRequired => Failure::new("source.sign_in"),
        SourceError::Permanent(failure) => failure,
    }
}

/// What the answer gave, or why it gave nothing yet.
enum Next {
    /// The next bytes.
    Data(Bytes),
    /// The workers were told to end.
    Stopped,
    /// Bytes are on the disk that no mark holds, the mark is due, and nothing comes.
    Idle,
}

/// The next bytes of the answer. An answer that ends before the range is complete is a broken
/// connection. When bytes wait for a mark, the wait for the answer ends at the time the mark is
/// due: the mark holds what is on the disk even when the data stops.
async fn next(
    stream: &mut ByteStream,
    stop: &mut Stop,
    cadence: &Cadence,
) -> Result<Next, Failure> {
    tokio::select! {
        data = stream.next() => match data {
            Some(chunk) => chunk.map(Next::Data).map_err(failure_of),
            None => Err(Failure::new("source.interrupted")),
        },
        () = stop.wait() => Ok(Next::Stopped),
        () = cadence.overdue() => Ok(Next::Idle),
    }
}

/// Whether the mark is due: after 2 seconds, or after 64 MiB.
fn due(since: Duration, bytes: u64) -> bool {
    since >= SAVE_EVERY || bytes >= PIECE
}

/// Counts what was written since the last mark.
struct Cadence {
    since: Instant,
    bytes: u64,
}

impl Cadence {
    fn new() -> Self {
        Self {
            since: Instant::now(),
            bytes: 0,
        }
    }

    /// Returns when bytes wait for a mark and the time of the mark has come; never when none wait.
    async fn overdue(&self) {
        if self.bytes == 0 {
            return std::future::pending().await;
        }
        tokio::time::sleep_until(self.since + SAVE_EVERY).await;
    }

    /// Notes `bytes` more; `true` when the mark is due, and then the count starts again.
    fn note(&mut self, bytes: u64) -> bool {
        self.bytes += bytes;
        let ready = due(self.since.elapsed(), self.bytes);
        if ready {
            *self = Self::new();
        }
        ready
    }
}

/// What one load counts: when the mark is due, and how far and how fast it is.
struct Tally {
    cadence: Cadence,
    meter: Meter,
}

/// What one load needs.
pub(super) struct Job<'a> {
    pub(super) id: &'a str,
    pub(super) source: &'a dyn RangedSource,
    pub(super) lane: &'a dyn Lane,
    pub(super) request: &'a Request,
    pub(super) item: &'a Item,
    pub(super) live: &'a Mutex<Live>,
    pub(super) report: &'a Report,
    pub(super) hub: &'a ProgressHub,
}

impl Job<'_> {
    /// Loads what is missing of every part. Stops at the first failure: until XDWL-134 is done
    /// nothing is tried again.
    pub(super) async fn run(
        &self,
        pieces: &[SavedPiece],
        stop: &mut Stop,
    ) -> Result<Ended, Failure> {
        let done = pieces.iter().map(|piece| piece.done).sum();
        let (meter, first) = Meter::start(self.id, self.item.size, done, Instant::now());
        self.hub.put(first);
        let mut tally = Tally {
            cadence: Cadence::new(),
            meter,
        };
        for piece in pieces
            .iter()
            .filter(|piece| piece.start + piece.done < piece.end)
        {
            let missing = piece.start + piece.done..piece.end;
            if self.load(missing, stop, &mut tally).await? == Ended::Stopped {
                return Ok(Ended::Stopped);
            }
        }
        Ok(Ended::Done)
    }

    async fn load(
        &self,
        range: Range<u64>,
        stop: &mut Stop,
        tally: &mut Tally,
    ) -> Result<Ended, Failure> {
        let item = self.item;
        let opened = self
            .source
            .open(self.request, item, range.clone(), self.lane);
        let opened = opened.await.map_err(failure_of)?;
        if opened.start != range.start {
            return Err(Failure::new("source.no_ranges"));
        }
        let mut stream = opened.stream;
        let mut at = range.start;
        while at < range.end {
            let data = match next(&mut stream, stop, &tally.cadence).await? {
                Next::Data(data) => data,
                Next::Stopped => return Ok(Ended::Stopped),
                Next::Idle => {
                    self.report.signal(Signal::Checkpoint).await;
                    tally.cadence = Cadence::new();
                    continue;
                }
            };
            let room = usize::try_from(range.end - at).unwrap_or(usize::MAX);
            let data = data.slice(..data.len().min(room));
            at += self.take(at, data, tally).await?;
        }
        Ok(Ended::Done)
    }

    /// Writes what came and, when the mark is due, tells the supervisor. Returns the bytes written.
    async fn take(&self, at: u64, data: Bytes, tally: &mut Tally) -> Result<u64, Failure> {
        let len = data.len() as u64;
        self.write(at, data).await?;
        if let Some(progress) = tally.meter.note(len, Instant::now()) {
            self.hub.put(progress);
        }
        if tally.cadence.note(len) {
            self.report.signal(Signal::Checkpoint).await;
        }
        Ok(len)
    }

    async fn write(&self, offset: u64, data: Bytes) -> Result<(), Failure> {
        let chunk = Chunk {
            offset,
            data,
            attempt: 0,
        };
        self.live.lock().await.writer.write(chunk).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use async_trait::async_trait;
    use xd_core::control::{Desired, Event, Events, New, Snapshot};
    use xd_core::files::FileHandle;
    use xd_core::lane::{Endpoint, LaneError, Stream as LaneStream};
    use xd_core::resume::Mark;
    use xd_core::source::{Opened, Probe};
    use xd_core::supervisor::{Keep, Supervisor, Work};
    use xd_core::writer::Writer;

    #[test]
    fn every_source_error_has_its_code() {
        let code = |error| failure_of(error).code;
        let broken = SourceError::Transient {
            retry_after_secs: None,
        };
        let busy = SourceError::Transient {
            retry_after_secs: Some(7),
        };
        assert_eq!(code(broken), "source.interrupted");
        assert_eq!(code(busy), "source.busy");
        assert_eq!(
            failure_of(SourceError::Transient {
                retry_after_secs: Some(7)
            })
            .values["retry_after"],
            "7"
        );
        assert_eq!(code(SourceError::Changed), "source.changed");
        assert_eq!(code(SourceError::AuthRequired), "source.sign_in");
        let permanent = SourceError::Permanent(Failure::new("source.missing"));
        assert_eq!(code(permanent), "source.missing");
    }

    #[test]
    fn the_mark_is_due_after_two_seconds_or_64_mib() {
        assert!(!due(Duration::from_millis(1999), PIECE - 1));
        assert!(due(SAVE_EVERY, 0));
        assert!(due(Duration::ZERO, PIECE));
    }

    fn silent() -> ByteStream {
        Box::pin(futures_util::stream::pending())
    }

    #[tokio::test(start_paused = true)]
    async fn silence_after_bytes_ends_the_wait_when_the_mark_is_due() {
        let mut cadence = Cadence::new();
        cadence.note(10);
        let started = Instant::now();
        let mut stream = silent();
        let (_tell, heard) = tokio::sync::watch::channel(false);
        let waited = next(&mut stream, &mut Stop(heard), &cadence).await;
        assert!(matches!(waited, Ok(Next::Idle)));
        assert_eq!(started.elapsed(), SAVE_EVERY);
    }

    #[tokio::test(start_paused = true)]
    async fn silence_without_bytes_waits_for_the_stop() {
        let (tell, heard) = tokio::sync::watch::channel(false);
        let cadence = Cadence::new();
        let mut stream = silent();
        let waiting = tokio::spawn(async move {
            let waited = next(&mut stream, &mut Stop(heard), &cadence).await;
            matches!(waited, Ok(Next::Stopped))
        });
        tokio::time::advance(SAVE_EVERY * 10).await;
        assert!(!waiting.is_finished());
        tell.send(true).unwrap();
        assert!(waiting.await.unwrap());
    }

    /// A file that keeps what is written and is always in order.
    struct Sink;

    #[async_trait]
    impl FileHandle for Sink {
        async fn write_at(&self, _: u64, _: Bytes) -> Result<(), Failure> {
            Ok(())
        }
        async fn read_at(&self, _: u64, _: u32) -> Result<Bytes, Failure> {
            Ok(Bytes::new())
        }
        async fn sync(&self) -> Result<(), Failure> {
            Ok(())
        }
    }

    struct NoWay;

    #[async_trait]
    impl Lane for NoWay {
        fn id(&self) -> &str {
            "none"
        }
        async fn lookup(&self, _: &str) -> Result<Option<Vec<std::net::IpAddr>>, LaneError> {
            Ok(None)
        }
        async fn connect(&self, _: &Endpoint) -> Result<Box<dyn LaneStream>, LaneError> {
            Err(LaneError::Unreachable)
        }
    }

    /// An answer that gives ten bytes and then nothing, and never ends.
    struct Stalls;

    #[async_trait]
    impl RangedSource for Stalls {
        async fn open(
            &self,
            _: &Request,
            _: &Item,
            range: Range<u64>,
            _: &dyn Lane,
        ) -> Result<Opened, SourceError> {
            let first = futures_util::stream::iter([Ok(Bytes::from_static(b"0123456789"))]);
            Ok(Opened {
                stream: Box::pin(first.chain(futures_util::stream::pending())),
                start: range.start,
                size: None,
                validator: None,
            })
        }
    }

    /// Runs one load over the answer that stalls and lets the supervisor count the marks.
    struct Loads {
        marks: Arc<std::sync::atomic::AtomicUsize>,
        marked: Arc<tokio::sync::Notify>,
        told_stop: Arc<tokio::sync::Notify>,
        ended: Arc<tokio::sync::Notify>,
    }

    #[async_trait]
    impl Work for Loads {
        async fn probe(&self, _: &Snapshot) -> Result<Probe, Failure> {
            Ok(Probe {
                items: vec![],
                resumable: true,
            })
        }
        async fn load(&self, _: &Snapshot, _: Probe, _: Option<Mark>, _: Stop, report: Report) {
            let item = Item {
                name: "a.bin".into(),
                size: Some(100),
                validator: None,
                modified: None,
                content_type: None,
                digests: vec![],
                mirrors: vec![],
            };
            let live = Mutex::new(Live {
                writer: Writer::new(Box::new(Sink), 0, vec![]),
                size: 100,
                validator: None,
                modified: None,
            });
            let request = Request::default();
            let hub = ProgressHub::new();
            let job = Job {
                id: "dl_1",
                source: &Stalls,
                lane: &NoWay,
                request: &request,
                item: &item,
                live: &live,
                report: &report,
                hub: &hub,
            };
            let piece = SavedPiece {
                start: 0,
                end: 100,
                done: 0,
            };
            let (tell, heard) = tokio::sync::watch::channel(false);
            let stop = Stop(heard);
            let told = self.told_stop.clone();
            tokio::spawn(async move {
                told.notified().await;
                tell.send(true).unwrap();
            });
            let mut stop = stop;
            assert_eq!(job.run(&[piece], &mut stop).await, Ok(Ended::Stopped));
            self.ended.notify_one();
        }
        async fn progress(&self, _: &Snapshot) -> Option<(u64, Mark)> {
            self.marks.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.marked.notify_one();
            None
        }
        async fn publish(&self, _: &Snapshot) -> Result<(), Failure> {
            Ok(())
        }
    }

    struct Nowhere;

    #[async_trait]
    impl Keep for Nowhere {
        async fn save(&self, _: &Snapshot, _: Option<&Mark>, _: &[Event]) -> Result<(), Failure> {
            Ok(())
        }
    }

    #[tokio::test(start_paused = true)]
    async fn bytes_that_stop_coming_are_marked_when_the_mark_is_due() {
        let work = Loads {
            marks: Arc::default(),
            marked: Arc::default(),
            told_stop: Arc::default(),
            ended: Arc::default(),
        };
        let (marks, marked) = (work.marks.clone(), work.marked.clone());
        let (told_stop, ended) = (work.told_stop.clone(), work.ended.clone());
        let events = Events(tokio::sync::broadcast::channel(16).0);
        let supervisor = Supervisor::new(Arc::new(Nowhere), Arc::new(work), events);
        let new = New {
            desired: Desired::Running,
            owner: "local".into(),
            by: "user".into(),
            ..New::default()
        };
        supervisor.add(new).await.unwrap();
        let started = Instant::now();
        // Ten bytes came and nothing else comes: the mark is asked for without more data.
        marked.notified().await;
        assert_eq!(marks.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(started.elapsed() >= SAVE_EVERY);
        // The cadence starts again: the next mark needs bytes that wait, and none came.
        tokio::time::advance(SAVE_EVERY * 10).await;
        assert_eq!(marks.load(std::sync::atomic::Ordering::SeqCst), 1);
        told_stop.notify_one();
        ended.notified().await;
    }

    #[tokio::test(start_paused = true)]
    async fn a_cadence_starts_again_after_a_mark() {
        let mut cadence = Cadence::new();
        assert!(!cadence.note(10));
        tokio::time::advance(SAVE_EVERY).await;
        assert!(cadence.note(10));
        assert_eq!(cadence.bytes, 0);
        assert!(!cadence.note(1));
        assert!(cadence.note(PIECE));
    }
}
