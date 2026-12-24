use std::time::Duration;
use xd_insight::domain::gain::{LaneShare, gain};

fn share(lane: &str, bytes: u64, secs: u64) -> LaneShare {
    LaneShare {
        lane: lane.to_string(),
        bytes,
        active: Duration::from_secs(secs),
    }
}

#[test]
fn two_lines_give_the_gain_ac1() {
    let shares = [
        share("main", 4_800_000_000, 100),
        share("second", 2_300_000_000, 100),
    ];
    let g = gain(&shares, "main", Duration::from_secs(100)).expect("a gain");
    assert_eq!(g.main_bytes_per_sec, 48_000_000);
    assert_eq!(g.all_bytes_per_sec, 71_000_000);
    let saved = g.saved.as_secs_f64();
    assert!((saved - 47.9).abs() < 0.1, "saved {saved}");
}

#[test]
fn one_lane_gives_none_ac2() {
    let shares = [share("main", 4_800_000_000, 100)];
    assert_eq!(gain(&shares, "main", Duration::from_secs(100)), None);
    assert_eq!(gain(&[], "main", Duration::from_secs(100)), None);
}

#[test]
fn two_entries_of_one_lane_are_one_lane() {
    let shares = [share("main", 1, 1), share("main", 1, 1)];
    assert_eq!(gain(&shares, "main", Duration::from_secs(2)), None);
}

#[test]
fn a_main_line_that_did_not_load_gives_none() {
    let shares = [share("a", 10, 1), share("b", 10, 1)];
    assert_eq!(gain(&shares, "main", Duration::from_secs(1)), None);
    let idle = [share("main", 0, 1), share("b", 10, 1)];
    assert_eq!(gain(&idle, "main", Duration::from_secs(1)), None);
    let never = [share("main", 10, 0), share("b", 10, 1)];
    assert_eq!(gain(&never, "main", Duration::from_secs(1)), None);
}

#[test]
fn a_zero_total_gives_none() {
    let shares = [share("main", 10, 1), share("b", 10, 1)];
    assert_eq!(gain(&shares, "main", Duration::ZERO), None);
}

#[test]
fn a_second_line_that_did_not_help_saves_nothing() {
    // Main alone would need 1 s for 10 bytes; the whole took 5 s, so nothing was saved.
    let shares = [share("main", 10, 1), share("b", 0, 5)];
    let g = gain(&shares, "main", Duration::from_secs(5)).expect("a gain");
    assert_eq!(g.saved, Duration::ZERO);
}
