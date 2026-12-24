//! How much a second line helped: the time that the main line alone would have needed, less the
//! time that the download took.
use std::collections::BTreeSet;
use std::time::Duration;

const NANOS: u128 = 1_000_000_000;

/// What one lane loaded and for how long it was busy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneShare {
    /// Name of the lane.
    pub lane: String,
    /// Bytes that came through this lane.
    pub bytes: u64,
    /// Time in which this lane had a connection that loaded.
    pub active: Duration,
}

/// What the other lanes brought.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gain {
    /// Bytes per second of the main lane: its bytes divided by its active time.
    pub main_bytes_per_sec: u64,
    /// Bytes per second of all lanes: all bytes divided by the time of the download.
    pub all_bytes_per_sec: u64,
    /// All bytes at the speed of the main lane, less the time of the download.
    pub saved: Duration,
}

fn per_second(bytes: u128, over: u128) -> u64 {
    u64::try_from(bytes * NANOS / over).unwrap_or(u64::MAX)
}

/// The gain of the lanes beside `main`, or `None` when it cannot be told: one lane only, a main
/// lane that loaded nothing, or a download without time.
#[must_use]
pub fn gain(shares: &[LaneShare], main: &str, total: Duration) -> Option<Gain> {
    let lanes: BTreeSet<&str> = shares.iter().map(|s| s.lane.as_str()).collect();
    let (main_bytes, main_active) = shares
        .iter()
        .filter(|s| s.lane == main)
        .fold((0_u128, 0_u128), |(b, a), s| {
            (b + u128::from(s.bytes), a + s.active.as_nanos())
        });
    let all_bytes: u128 = shares.iter().map(|s| u128::from(s.bytes)).sum();
    if lanes.len() < 2 || main_bytes == 0 || main_active == 0 || total.is_zero() {
        return None;
    }
    let main_speed = per_second(main_bytes, main_active);
    let alone = all_bytes * NANOS / u128::from(main_speed.max(1));
    let saved = alone.saturating_sub(total.as_nanos());
    Some(Gain {
        main_bytes_per_sec: main_speed,
        all_bytes_per_sec: per_second(all_bytes, total.as_nanos()),
        saved: Duration::from_nanos(u64::try_from(saved).unwrap_or(u64::MAX)),
    })
}

/// Whole seconds of a time, rounded to the nearest second.
#[must_use]
pub fn seconds(time: Duration) -> u64 {
    (time + Duration::from_millis(500)).as_secs()
}
