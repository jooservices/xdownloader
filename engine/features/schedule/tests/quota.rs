//! Data quota per period: when the bytes of the last period are used up, downloads wait.
use std::time::Duration;
use xd_feature_schedule::quota::{CODE, Quota, USAGE_TABLE, hold, next_free};

const MIN: i64 = 60_000;
const GB: u64 = 1_000_000_000;

/// Unix milliseconds of a clock time on one fixed day.
fn at(hour: i64, minute: i64) -> i64 {
    (hour * 60 + minute) * MIN
}

fn hourly(gb: u64) -> Quota {
    Quota {
        bytes: gb * GB,
        every: Duration::from_secs(3600),
    }
}

#[test]
fn ac1_used_up_waits_until_the_oldest_minutes_leave() {
    let used = [(at(10, 0), 2 * GB), (at(10, 20), 3 * GB)];
    assert_eq!(next_free(&used, &hourly(5), at(10, 30)), Some(at(11, 0)));
    let failure = hold(&used, &hourly(5), at(10, 30)).expect("held");
    assert_eq!(failure.code, CODE);
    assert_eq!(failure.values["until"], at(11, 0).to_string());
}

#[test]
fn free_when_bytes_are_left_or_nothing_was_used() {
    assert_eq!(next_free(&[], &hourly(5), at(10, 30)), None);
    let used = [(at(10, 0), 4 * GB)];
    assert_eq!(next_free(&used, &hourly(5), at(10, 30)), None);
    assert!(hold(&used, &hourly(5), at(10, 30)).is_none());
}

#[test]
fn minutes_older_than_the_period_do_not_count() {
    let used = [(at(8, 0), 9 * GB), (at(9, 30), GB)];
    assert_eq!(next_free(&used, &hourly(5), at(10, 30)), None);
    // exactly one period old: already gone
    let used = [(at(9, 30), 5 * GB)];
    assert_eq!(next_free(&used, &hourly(5), at(10, 30)), None);
}

#[test]
fn order_of_the_minutes_does_not_matter() {
    let used = [(at(10, 20), 3 * GB), (at(10, 0), 2 * GB)];
    assert_eq!(next_free(&used, &hourly(5), at(10, 30)), Some(at(11, 0)));
}

#[test]
fn the_newest_minutes_may_have_to_leave_too() {
    let used = [(at(10, 0), GB), (at(10, 10), GB), (at(10, 20), 4 * GB)];
    assert_eq!(next_free(&used, &hourly(5), at(10, 30)), Some(at(11, 10)));
}

#[test]
fn ac2_a_clock_set_back_neither_grows_nor_blocks_for_ever() {
    let used = [(at(10, 0), 2 * GB), (at(10, 20), 3 * GB)];
    let before = next_free(&used, &hourly(5), at(10, 30)).expect("held");
    let after = next_free(&used, &hourly(5), at(9, 0)).expect("held");
    assert!(after > at(9, 0), "still held now");
    assert!(
        after <= at(9, 0) + 3_600_000,
        "free one period after the jump"
    );
    assert!(after <= before);
    // the jump does not add bytes: the same used bytes are all that is counted
    let small = [(at(10, 0), GB)];
    assert_eq!(next_free(&small, &hourly(5), at(9, 0)), None);
}

#[test]
fn a_quota_of_nothing_holds_for_one_period() {
    let none = Quota {
        bytes: 0,
        every: Duration::from_secs(3600),
    };
    assert_eq!(next_free(&[], &none, at(10, 0)), Some(at(11, 0)));
}

#[test]
fn huge_values_do_not_overflow() {
    let huge = Quota {
        bytes: u64::MAX,
        every: Duration::MAX,
    };
    let used = [(i64::MAX, u64::MAX), (0, u64::MAX)];
    assert_eq!(next_free(&used, &huge, i64::MAX - 1), Some(i64::MAX));
}

#[test]
fn the_table_is_named_after_the_module() {
    assert!(USAGE_TABLE.contains("schedule_usage(minute INTEGER PRIMARY KEY, bytes INTEGER)"));
}
