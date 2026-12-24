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

/// The next bytes of the answer; `None` when the workers were told to end. An answer that ends
/// before the range is complete is a broken connection.
async fn next(stream: &mut ByteStream, stop: &mut Stop) -> Result<Option<Bytes>, Failure> {
    tokio::select! {
        data = stream.next() => match data {
            Some(chunk) => chunk.map(Some).map_err(failure_of),
            None => Err(Failure::new("source.interrupted")),
        },
        () = stop.wait() => Ok(None),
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
            let Some(data) = next(&mut stream, stop).await? else {
                return Ok(Ended::Stopped);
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
