//! Data quota per period: the bytes of the last period are summed and, when used up, downloads wait.
use std::time::Duration;
use xd_core::control::Failure;

/// Code of the hold while the quota is used up; its value `until` is Unix milliseconds.
pub const CODE: &str = "quota.used";
/// The table of the bytes of each minute; rows older than 24 hours are removed.
pub const USAGE_TABLE: &str =
    "CREATE TABLE schedule_usage(minute INTEGER PRIMARY KEY, bytes INTEGER)";

/// Bytes allowed in every period.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quota {
    /// Bytes allowed per period.
    pub bytes: u64,
    /// Length of the period.
    pub every: Duration,
}

/// When downloads may go on, in Unix milliseconds; `None` when they are free now.
///
/// `used` holds (minute in Unix milliseconds, bytes). A minute after `now` means the clock
/// was set back: it is treated as used now, so the wait never grows beyond one period.
pub fn next_free(used: &[(i64, u64)], quota: &Quota, now: i64) -> Option<i64> {
    let every = i64::try_from(quota.every.as_millis()).unwrap_or(i64::MAX);
    let mut counted: Vec<(i64, u64)> = used
        .iter()
        .map(|&(minute, bytes)| (minute.min(now), bytes))
        .filter(|&(minute, _)| minute.saturating_add(every) > now)
        .collect();
    counted.sort_by_key(|&(minute, _)| minute);
    let mut total = counted
        .iter()
        .fold(0u64, |sum, &(_, bytes)| sum.saturating_add(bytes));
    if total < quota.bytes {
        return None;
    }
    for (minute, bytes) in counted {
        total = total.saturating_sub(bytes);
        if total < quota.bytes {
            return Some(minute.saturating_add(every));
        }
    }
    Some(now.saturating_add(every))
}

/// The hold to put on downloads: [`CODE`] with `until`, or `None` when they are free now.
pub fn hold(used: &[(i64, u64)], quota: &Quota, now: i64) -> Option<Failure> {
    next_free(used, quota, now).map(|until| Failure::new(CODE).with("until", until))
}
