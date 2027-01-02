//! Chooses the next worker count from measured transfer speeds.

/// One measurement window for a connection count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Number of connections used for this measurement.
    pub connections: u16,
    /// Mean transfer speed, in bytes per second.
    pub bytes_per_sec: u64,
    /// Whether opening a connection was refused in this window.
    pub refused: bool,
}

/// Chooses the connection count for the next measurement window.
///
/// Starts at four, grows by half when the speed improves by at least ten percent, and returns to
/// the best measured count when a probe does not improve enough.
#[must_use]
pub fn step(history: &[Sample], limit: u16) -> u16 {
    step_with_threshold(history, limit, 10)
}

/// Applies a configurable speed-growth threshold for the worker pool.
#[must_use]
pub(crate) fn step_with_threshold(history: &[Sample], limit: u16, threshold: u16) -> u16 {
    let limit = limit.max(1);
    let Some(latest) = history.last() else {
        return 4.min(limit);
    };
    let refused_limit = history
        .iter()
        .filter(|sample| sample.refused)
        .map(|sample| sample.connections.saturating_sub(1).max(1))
        .min();
    let limit = refused_limit.map_or(limit, |refused| limit.min(refused));
    if latest.refused {
        return latest.connections.saturating_sub(1).max(1).min(limit);
    }
    let latest_count = latest.connections.max(1).min(limit);
    let Some(best_before) = best_sample(&history[..history.len() - 1]) else {
        return next_count(latest_count, limit);
    };
    let best = if latest.bytes_per_sec > best_before.bytes_per_sec
        || (latest.bytes_per_sec == best_before.bytes_per_sec
            && latest_count < best_before.connections)
    {
        *latest
    } else {
        best_before
    };
    if latest_count > best_before.connections {
        return if grew_enough(latest.bytes_per_sec, best_before.bytes_per_sec, threshold) {
            next_count(latest_count, limit)
        } else {
            best_before.connections.max(1).min(limit)
        };
    }
    best.connections.max(1).min(limit)
}

fn best_sample(history: &[Sample]) -> Option<Sample> {
    history
        .iter()
        .copied()
        .filter(|sample| !sample.refused)
        .reduce(|best, sample| {
            if sample.bytes_per_sec > best.bytes_per_sec
                || (sample.bytes_per_sec == best.bytes_per_sec
                    && sample.connections < best.connections)
            {
                sample
            } else {
                best
            }
        })
}

fn grew_enough(current: u64, best: u64, threshold: u16) -> bool {
    best > 0 && u128::from(current) * 100 >= u128::from(best) * (100 + u128::from(threshold))
}

fn next_count(current: u16, limit: u16) -> u16 {
    current
        .saturating_add((current / 2).max(1))
        .min(limit)
        .max(1)
}

#[cfg(test)]
mod tests {
    use super::{Sample, step, step_with_threshold};

    fn speed(connections: u16) -> u64 {
        match connections {
            0..=4 => 400,
            5..=6 => 800,
            7..=9 => 1_000,
            10..=15 => 850,
            _ => 500,
        }
    }

    #[test]
    fn ac1_settles_near_the_best_fixed_connection_count() {
        let mut history = Vec::new();
        let mut next = step(&history, 32);
        let mut answers = Vec::new();
        for _ in 0..20 {
            history.push(Sample {
                connections: next,
                bytes_per_sec: speed(next),
                refused: false,
            });
            next = step(&history, 32);
            answers.push(next);
        }

        let best_fixed_speed = speed(8);
        assert!(
            answers[15..]
                .iter()
                .all(|count| { speed(*count) * 100 >= best_fixed_speed * 90 })
        );
    }

    #[test]
    fn ac2_refusal_steps_below_and_caps_the_following_choices() {
        let mut history = vec![
            Sample {
                connections: 8,
                bytes_per_sec: 900,
                refused: false,
            },
            Sample {
                connections: 12,
                bytes_per_sec: 0,
                refused: true,
            },
        ];
        let mut next = step(&history, 32);
        assert!(next <= 11);
        for _ in 0..20 {
            history.push(Sample {
                connections: next,
                bytes_per_sec: speed(next),
                refused: false,
            });
            next = step(&history, 32);
            assert!(next <= 11);
        }
    }

    #[test]
    fn starts_at_four_and_respects_a_smaller_limit() {
        assert_eq!(step(&[], 32), 4);
        assert_eq!(step(&[], 2), 2);
        assert_eq!(step(&[], 0), 1);
    }

    #[test]
    fn grows_by_half_when_the_configured_growth_threshold_is_met() {
        let history = [
            Sample {
                connections: 4,
                bytes_per_sec: 100,
                refused: false,
            },
            Sample {
                connections: 6,
                bytes_per_sec: 115,
                refused: false,
            },
        ];
        assert_eq!(step(&history, 32), 9);
        assert_eq!(step_with_threshold(&history, 32, 20), 4);
    }

    #[test]
    fn stays_at_the_best_count_after_a_slower_probe() {
        let history = [
            Sample {
                connections: 4,
                bytes_per_sec: 100,
                refused: false,
            },
            Sample {
                connections: 6,
                bytes_per_sec: 100,
                refused: false,
            },
        ];
        assert_eq!(step(&history, 32), 4);
        let mut returned = history.to_vec();
        returned.push(Sample {
            connections: 4,
            bytes_per_sec: 100,
            refused: false,
        });
        assert_eq!(step(&returned, 32), 4);
    }

    #[test]
    fn refusal_at_the_minimum_keeps_the_minimum_and_limit_is_a_ceiling() {
        let history = [
            Sample {
                connections: 1,
                bytes_per_sec: 0,
                refused: true,
            },
            Sample {
                connections: 1,
                bytes_per_sec: 100,
                refused: false,
            },
        ];
        assert_eq!(step(&history, 32), 1);
        assert_eq!(
            step(
                &[Sample {
                    connections: 2,
                    bytes_per_sec: 100,
                    refused: false,
                }],
                2
            ),
            2
        );
    }

    #[test]
    fn zero_speed_does_not_count_as_a_growth() {
        let history = [
            Sample {
                connections: 4,
                bytes_per_sec: 0,
                refused: false,
            },
            Sample {
                connections: 6,
                bytes_per_sec: 0,
                refused: false,
            },
        ];
        assert_eq!(step(&history, 32), 4);
    }

    #[test]
    fn equal_speed_prefers_the_lower_connection_count() {
        let history = [
            Sample {
                connections: 8,
                bytes_per_sec: 100,
                refused: false,
            },
            Sample {
                connections: 4,
                bytes_per_sec: 100,
                refused: false,
            },
            Sample {
                connections: 2,
                bytes_per_sec: 50,
                refused: false,
            },
        ];
        assert_eq!(step(&history[..2], 32), 4);
        assert_eq!(step(&history, 32), 4);
    }

    #[test]
    fn a_zero_speed_baseline_does_not_grow_and_the_test_speed_covers_the_high_range() {
        let history = [
            Sample {
                connections: 4,
                bytes_per_sec: 0,
                refused: false,
            },
            Sample {
                connections: 6,
                bytes_per_sec: 1,
                refused: false,
            },
        ];
        assert_eq!(step(&history, 32), 4);
        assert_eq!(speed(16), 500);
    }
}
