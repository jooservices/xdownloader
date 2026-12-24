//! Tells how far a download is, how fast it goes and how long it still takes, from the bytes that arrive.
use std::time::Duration;

use tokio::time::Instant;
use xd_api_kit::Progress;

/// A new progress is told at most this often; the feed sends four a second.
const EVERY: Duration = Duration::from_millis(250);

/// Counts the bytes of one download that is loading.
pub(super) struct Meter {
    id: String,
    size: Option<u64>,
    done: u64,
    since: Instant,
    counted: u64,
}

impl Meter {
    /// A meter for a download that has `done` bytes already, and its first progress: the size is known at once.
    pub(super) fn start(id: &str, size: Option<u64>, done: u64, now: Instant) -> (Self, Progress) {
        let meter = Self {
            id: id.to_string(),
            size,
            done,
            since: now,
            counted: 0,
        };
        let first = meter.progress(0);
        (meter, first)
    }

    /// Notes `bytes` more; the progress when `EVERY` has passed since the last one, with the speed of that time.
    pub(super) fn note(&mut self, bytes: u64, now: Instant) -> Option<Progress> {
        self.done += bytes;
        self.counted += bytes;
        let span = now.saturating_duration_since(self.since);
        if span < EVERY {
            return None;
        }
        let per_sec =
            self.counted.saturating_mul(1000) / u64::try_from(span.as_millis()).unwrap_or(u64::MAX);
        self.since = now;
        self.counted = 0;
        Some(self.progress(per_sec))
    }

    fn progress(&self, per_sec: u64) -> Progress {
        let left = self.size.map(|size| size.saturating_sub(self.done));
        Progress {
            id: self.id.clone(),
            done: self.done,
            size: self.size,
            bytes_per_sec: per_sec,
            left_seconds: left
                .filter(|_| per_sec > 0)
                .map(|bytes| bytes.div_ceil(per_sec)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn the_first_progress_names_the_size_and_what_is_done() {
        let (_, first) = Meter::start("dl_a", Some(100), 40, Instant::now());
        assert_eq!(
            first,
            Progress {
                id: "dl_a".into(),
                done: 40,
                size: Some(100),
                bytes_per_sec: 0,
                left_seconds: None,
            }
        );
    }

    #[test]
    fn a_progress_comes_after_250_ms_with_the_speed_and_the_time_left() {
        let start = Instant::now();
        let (mut meter, _) = Meter::start("dl_a", Some(1000), 0, start);
        assert_eq!(meter.note(100, at(start, 249)), None);
        let told = meter.note(100, at(start, 250)).unwrap();
        assert_eq!((told.done, told.bytes_per_sec), (200, 800));
        assert_eq!(told.left_seconds, Some(1));
        assert_eq!(meter.note(10, at(start, 300)), None);
        let next = meter.note(190, at(start, 500)).unwrap();
        assert_eq!((next.done, next.bytes_per_sec), (400, 800));
        assert_eq!(next.left_seconds, Some(1));
    }

    #[test]
    fn nothing_is_told_about_the_time_left_when_the_size_or_the_speed_is_unknown() {
        let start = Instant::now();
        let (mut unknown, _) = Meter::start("dl_a", None, 0, start);
        let told = unknown.note(10, at(start, 250)).unwrap();
        assert_eq!((told.size, told.left_seconds), (None, None));
        let (mut idle, _) = Meter::start("dl_b", Some(10), 0, start);
        let told = idle.note(0, at(start, 250)).unwrap();
        assert_eq!((told.bytes_per_sec, told.left_seconds), (0, None));
    }

    #[test]
    fn more_bytes_than_the_size_leave_no_time() {
        let start = Instant::now();
        let (mut meter, _) = Meter::start("dl_a", Some(10), 0, start);
        let told = meter.note(50, at(start, 250)).unwrap();
        assert_eq!(told.left_seconds, Some(0));
    }
}
