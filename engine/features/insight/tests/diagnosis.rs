use std::time::Duration;
use xd_insight::domain::diagnosis::{Bottleneck, Waits, diagnose};

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn sample(server: u64, network: u64, disk: u64, cpu: u64, limit: u64) -> Waits {
    Waits {
        server: ms(server),
        network: ms(network),
        disk: ms(disk),
        cpu: ms(cpu),
        limit: ms(limit),
    }
}

fn five(each: Waits) -> Vec<Waits> {
    vec![each; 5]
}

#[test]
fn names_each_cause_when_it_has_ninety_percent() {
    let cases = [
        (Bottleneck::Server, sample(90, 3, 3, 2, 2)),
        (Bottleneck::Network, sample(3, 90, 3, 2, 2)),
        (Bottleneck::Disk, sample(3, 3, 90, 2, 2)),
        (Bottleneck::Cpu, sample(3, 2, 2, 90, 3)),
        (Bottleneck::Limit, sample(3, 2, 2, 3, 90)),
    ];
    for (want, each) in cases {
        let d = diagnose(&five(each), 1000, Some(2000), 0);
        assert_eq!(d.bottleneck, want);
        let p = &d.percent;
        assert_eq!(p.server + p.network + p.disk + p.cpu + p.limit, 100);
        assert_eq!(d.samples, 5);
    }
}

#[test]
fn percent_values_add_up_to_one_hundred_with_uneven_shares() {
    let d = diagnose(&five(sample(1, 1, 1, 0, 0)), 0, None, 0);
    let p = &d.percent;
    assert_eq!(p.server + p.network + p.disk + p.cpu + p.limit, 100);
    assert_eq!((p.server, p.network, p.disk), (34, 33, 33));
    assert_eq!(d.bottleneck, Bottleneck::Server);
}

#[test]
fn four_samples_are_not_enough() {
    let d = diagnose(&vec![sample(0, 0, 90, 0, 0); 4], 10, Some(20), 0);
    assert_eq!(d.bottleneck, Bottleneck::Unknown);
    assert_eq!(d.samples, 4);
}

#[test]
fn no_samples_is_unknown() {
    let d = diagnose(&[], 0, None, 0);
    assert_eq!(d.bottleneck, Bottleneck::Unknown);
    assert_eq!(d.samples, 0);
}

#[test]
fn only_the_last_five_samples_count() {
    let mut all = vec![sample(0, 0, 100, 0, 0); 3];
    all.extend(vec![sample(100, 0, 0, 0, 0); 5]);
    let d = diagnose(&all, 0, None, 0);
    assert_eq!(d.bottleneck, Bottleneck::Server);
    assert_eq!(d.percent.server, 100);
    assert_eq!(d.samples, 8);
}

#[test]
fn five_samples_without_any_wait_are_unknown() {
    let d = diagnose(&five(sample(0, 0, 0, 0, 0)), 0, None, 0);
    assert_eq!(d.bottleneck, Bottleneck::Unknown);
    assert_eq!(d.percent.server, 0);
    assert_eq!(d.samples, 5);
}

#[test]
fn spare_is_the_line_minus_the_present_speed() {
    let d = diagnose(&five(sample(1, 0, 0, 0, 0)), 750, Some(1000), 0);
    assert_eq!(d.per_connection_bytes_per_sec, 750);
    assert_eq!(d.spare_bytes_per_sec, 250);
    assert_eq!(d.spare_percent, 25);
}

#[test]
fn spare_is_zero_when_faster_than_the_line_or_line_unknown() {
    let faster = diagnose(&five(sample(1, 0, 0, 0, 0)), 2000, Some(1000), 0);
    assert_eq!((faster.spare_bytes_per_sec, faster.spare_percent), (0, 0));
    let none = diagnose(&five(sample(1, 0, 0, 0, 0)), 2000, None, 0);
    assert_eq!((none.spare_bytes_per_sec, none.spare_percent), (0, 0));
    let zero = diagnose(&five(sample(1, 0, 0, 0, 0)), 0, Some(0), 0);
    assert_eq!((zero.spare_bytes_per_sec, zero.spare_percent), (0, 0));
}

#[test]
fn spare_percent_does_not_overflow_on_huge_lines() {
    let d = diagnose(&five(sample(1, 0, 0, 0, 0)), 0, Some(u64::MAX), 0);
    assert_eq!(d.spare_percent, 100);
}

#[test]
fn huge_waits_do_not_overflow() {
    let big = Waits {
        server: Duration::MAX,
        network: Duration::MAX,
        disk: Duration::ZERO,
        cpu: Duration::ZERO,
        limit: Duration::ZERO,
    };
    let d = diagnose(&five(big), 0, None, 0);
    assert_eq!(d.percent.server + d.percent.network, 100);
}

#[test]
fn answer_is_written_as_the_api_book_says() {
    let d = diagnose(&five(sample(0, 0, 9, 0, 1)), 5, Some(10), 0);
    let v = serde_json::to_value(d).unwrap();
    assert_eq!(v["bottleneck"], "disk");
    assert_eq!(v["percent"]["disk"], 90);
    assert_eq!(v["per_connection_bytes_per_sec"], 5);
    assert_eq!(v["spare_bytes_per_sec"], 5);
    assert_eq!(v["spare_percent"], 50);
    assert_eq!(v["samples"], 5);
    assert_eq!(
        serde_json::to_value(Bottleneck::Unknown).unwrap(),
        "unknown"
    );
}
