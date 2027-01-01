//! Pure, speed-based selection of a byte range for a free connection.

use std::{ops::Range, time::Duration};

/// The default minimum missing range size callers pass to [`next`].
pub const DEFAULT_MIN_SPLIT: u64 = 1024 * 1024;

/// The result of asking the planner for work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// Bytes that were not assigned to a worker.
    Take(Range<u64>),
    /// Bytes already owned by a worker that the free connection may race.
    Race(Range<u64>),
    /// No eligible known-size missing bytes remain.
    Nothing,
}

/// A worker identifier used by the planner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct WorkerId(pub u32);

/// The part of an existing worker's range that a free worker may duplicate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Race {
    /// Bytes requested by both workers.
    pub range: Range<u64>,
    /// The worker that already owns the bytes.
    pub first: WorkerId,
    /// The worker that takes the duplicate request.
    pub second: WorkerId,
}

/// Limits that decide when a slow worker has enough time left to justify a duplicate request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RacePolicy {
    /// The existing worker must need strictly longer than this to finish its missing bytes.
    pub minimum_time_remaining: Duration,
    /// The existing worker's remaining time must be strictly greater than this multiple of the
    /// free worker's estimated time.
    pub free_time_factor: u64,
}

impl Default for RacePolicy {
    fn default() -> Self {
        Self {
            minimum_time_remaining: Duration::from_secs(2),
            free_time_factor: 2,
        }
    }
}

/// A file piece and the progress and speed of its current worker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    /// Inclusive beginning of the piece.
    pub start: u64,
    /// Exclusive end of the piece. `u64::MAX` means unknown size.
    pub end: u64,
    /// Bytes completed from `start`.
    pub done: u64,
    /// Worker currently assigned to this piece, if any.
    pub worker: Option<WorkerId>,
    /// Measured worker speed in bytes per second.
    pub bytes_per_sec: u64,
}

/// Selects the missing range with the longest estimated time remaining.
pub fn next(map: &[Piece], free_speed: u64, min_split: u64) -> Next {
    next_with_policy(map, free_speed, min_split, RacePolicy::default())
}

/// Selects work with the supplied race thresholds.
pub fn next_with_policy(
    map: &[Piece],
    free_speed: u64,
    min_split: u64,
    policy: RacePolicy,
) -> Next {
    let Some(selected) = select(map, free_speed, min_split, policy) else {
        return Next::Nothing;
    };
    if selected.worker.is_some() {
        Next::Race(selected.range)
    } else {
        Next::Take(split_range(&selected))
    }
}

/// Returns race details for an eligible owned piece, assigning the free worker the given id.
pub fn next_race(
    map: &[Piece],
    free_speed: u64,
    min_split: u64,
    policy: RacePolicy,
    second: WorkerId,
) -> Option<Race> {
    let Next::Race(range) = next_with_policy(map, free_speed, min_split, policy) else {
        return None;
    };
    let selected = select(map, free_speed, min_split, policy)?;
    Some(Race {
        range,
        first: selected.worker?,
        second,
    })
}

/// Whether a duplicate request is useful under the default policy.
pub fn worth_a_race(left: u64, its_speed: u64, free_speed: u64) -> bool {
    worth_a_race_with_policy(left, its_speed, free_speed, RacePolicy::default())
}

/// Whether a duplicate request is useful under a caller supplied policy.
pub fn worth_a_race_with_policy(
    left: u64,
    its_speed: u64,
    free_speed: u64,
    policy: RacePolicy,
) -> bool {
    left > 0
        && its_speed > 0
        && free_speed > 0
        && longer_than(left, its_speed, policy.minimum_time_remaining)
        && u128::from(free_speed) > u128::from(its_speed) * u128::from(policy.free_time_factor)
}

fn select(map: &[Piece], free_speed: u64, min_split: u64, policy: RacePolicy) -> Option<Candidate> {
    let mut selected: Option<Candidate> = None;
    for (index, _) in map.iter().enumerate() {
        if let Some(candidate) = candidate(map, index, free_speed, min_split, policy) {
            let replace = selected
                .as_ref()
                .is_none_or(|current| has_more_time(&candidate, current));
            if replace {
                selected = Some(candidate);
            }
        }
    }

    selected
}

fn split_range(selected: &Candidate) -> Range<u64> {
    let length = selected.range.end - selected.range.start;
    let take_length = split_length(length, selected.free_speed, selected.piece_speed);
    selected.range.end - take_length..selected.range.end
}

fn longer_than(left: u64, speed: u64, minimum: Duration) -> bool {
    let seconds = u128::from(minimum.as_secs());
    let nanos = u128::from(minimum.subsec_nanos());
    let required = u128::from(speed) * seconds + u128::from(speed) * nanos / 1_000_000_000;
    u128::from(left) > required
}

struct Candidate {
    range: Range<u64>,
    piece_speed: u64,
    free_speed: u64,
    worker: Option<WorkerId>,
}

fn candidate(
    map: &[Piece],
    index: usize,
    free_speed: u64,
    min_split: u64,
    policy: RacePolicy,
) -> Option<Candidate> {
    let piece = &map[index];
    let range = missing_range(piece)?;
    if range.end - range.start < min_split {
        return None;
    }
    let (piece_speed, free_speed) = effective_speeds(map, index, free_speed);
    if piece.worker.is_some()
        && !worth_a_race_with_policy(range.end - range.start, piece_speed, free_speed, policy)
    {
        return None;
    }
    Some(Candidate {
        range,
        piece_speed,
        free_speed,
        worker: piece.worker,
    })
}

fn missing_range(piece: &Piece) -> Option<Range<u64>> {
    if piece.end == u64::MAX || piece.end <= piece.start {
        return None;
    }
    let start = piece.start.saturating_add(piece.done).min(piece.end);
    if start >= piece.end {
        None
    } else {
        Some(start..piece.end)
    }
}

fn effective_speeds(map: &[Piece], index: usize, free_speed: u64) -> (u64, u64) {
    let measured_piece = map[index].bytes_per_sec;
    let piece_speed = if measured_piece == 0 {
        mean_speed(map, Some(index))
    } else {
        measured_piece
    };
    let free_speed = if free_speed == 0 {
        mean_speed(map, None)
    } else {
        free_speed
    };
    (piece_speed, free_speed)
}

fn mean_speed(map: &[Piece], excluded: Option<usize>) -> u64 {
    let mut total = 0_u128;
    let mut count = 0_u128;
    for (index, piece) in map.iter().enumerate() {
        if Some(index) != excluded && piece.bytes_per_sec > 0 {
            total = total.saturating_add(u128::from(piece.bytes_per_sec));
            count = count.saturating_add(1);
        }
    }
    total
        .checked_div(count)
        .map(|mean| mean.min(u128::from(u64::MAX)) as u64)
        .unwrap_or(1)
}

fn has_more_time(candidate: &Candidate, current: &Candidate) -> bool {
    let candidate_length = u128::from(candidate.range.end - candidate.range.start);
    let current_length = u128::from(current.range.end - current.range.start);
    candidate_length * u128::from(current.piece_speed)
        > current_length * u128::from(candidate.piece_speed)
}

fn split_length(length: u64, free_speed: u64, piece_speed: u64) -> u64 {
    if length == 1 {
        return 1;
    }
    let numerator = u128::from(length) * u128::from(free_speed);
    let denominator = u128::from(free_speed) + u128::from(piece_speed);
    let raw = (numerator / denominator) as u64;
    raw.max(1).min(length - 1)
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_MIN_SPLIT, Next, Piece, RacePolicy, WorkerId, next, next_race, worth_a_race,
        worth_a_race_with_policy,
    };
    use std::ops::Range;

    fn piece(start: u64, end: u64, done: u64, worker: Option<u32>, speed: u64) -> Piece {
        Piece {
            start,
            end,
            done,
            worker: worker.map(WorkerId),
            bytes_per_sec: speed,
        }
    }

    fn deterministic_random(state: &mut u64) -> u64 {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        *state
    }

    fn expected_missing(map: &[Piece]) -> Vec<Range<u64>> {
        map.iter()
            .filter(|piece| piece.end != u64::MAX && piece.end > piece.start)
            .filter_map(|piece| {
                let start = piece.start.saturating_add(piece.done).min(piece.end);
                (start < piece.end).then_some(start..piece.end)
            })
            .collect()
    }

    fn merge_adjacent(mut ranges: Vec<Range<u64>>) -> Vec<Range<u64>> {
        ranges.sort_by_key(|range| range.start);
        let mut merged: Vec<Range<u64>> = Vec::new();
        for range in ranges {
            if let Some(last) = merged.last_mut()
                && last.end == range.start
            {
                last.end = range.end;
                continue;
            }
            merged.push(range);
        }
        merged
    }

    fn take_result(result: Next) -> (Option<Range<u64>>, bool) {
        match result {
            Next::Take(range) => (Some(range), false),
            Next::Race(range) => (Some(range), true),
            Next::Nothing => (None, false),
        }
    }

    fn subtract_take(map: &mut Vec<Piece>, taken: &Range<u64>) {
        let index = map
            .iter()
            .position(|piece| {
                piece.worker.is_none()
                    && piece.end == taken.end
                    && piece.start.saturating_add(piece.done).min(piece.end) <= taken.start
            })
            .expect("Take must be a suffix of one unowned piece");
        if map[index]
            .start
            .saturating_add(map[index].done)
            .min(map[index].end)
            == taken.start
        {
            map.remove(index);
        } else {
            map[index].end = taken.start;
        }
    }

    #[test]
    fn splits_the_slowest_piece_ac1() {
        let map = [
            piece(0, 100_000_000, 0, None, 10_000_000),
            piece(100_000_000, 200_000_000, 90_000_000, Some(2), 10_000_000),
        ];
        assert_eq!(
            next(&map, 10_000_000, DEFAULT_MIN_SPLIT),
            Next::Take(50_000_000..100_000_000)
        );
    }

    #[test]
    fn random_non_racing_maps_cover_missing_bytes_once_ac2() {
        let mut state = 0x9e37_79b9_7f4a_7c15;
        for _ in 0..1_000 {
            let count = (deterministic_random(&mut state) % 8 + 1) as usize;
            let mut map = Vec::with_capacity(count);
            let mut start = 0;
            for _ in 0..count {
                let length = deterministic_random(&mut state) % 31 + 2;
                let done = deterministic_random(&mut state) % length;
                let speed = deterministic_random(&mut state) % 100 + 1;
                map.push(piece(start, start + length, done, None, speed));
                start += length;
            }
            let expected = merge_adjacent(expected_missing(&map));
            let mut actual = Vec::new();
            let mut finished = false;
            for _ in 0..512 {
                let (range, raced) =
                    take_result(next(&map, deterministic_random(&mut state) % 100 + 1, 1));
                assert!(!raced);
                if let Some(range) = range {
                    subtract_take(&mut map, &range);
                    actual.push(range);
                } else {
                    finished = true;
                    break;
                }
            }
            assert!(finished);
            let actual = merge_adjacent(actual);
            assert_eq!(actual, expected);
            assert!(actual.windows(2).all(|pair| pair[0].end <= pair[1].start));
        }
    }

    #[test]
    fn does_not_split_unknown_size_ac3() {
        let map = [piece(0, u64::MAX, 0, Some(1), 1)];
        assert_eq!(next(&map, 1, 1), Next::Nothing);
    }

    #[test]
    fn takes_the_right_side_and_uses_the_speed_ratio() {
        let map = [piece(0, 10, 0, None, 2)];
        assert_eq!(next(&map, 6, 1), Next::Take(3..10));
    }

    #[test]
    fn races_an_owned_piece() {
        let map = [piece(0, 100, 0, Some(7), 1)];
        assert_eq!(next(&map, 3, 1), Next::Race(0..100));
    }

    #[test]
    fn plans_a_qualifying_last_piece_race_ac1() {
        let map = (0..8)
            .map(|worker| {
                piece(
                    u64::from(worker) * 10_000_000,
                    u64::from(worker + 1) * 10_000_000,
                    if worker == 7 { 5_000_000 } else { 10_000_000 },
                    Some(worker),
                    1_000_000,
                )
            })
            .collect::<Vec<_>>();
        let race = next_race(
            &map,
            10_000_000,
            DEFAULT_MIN_SPLIT,
            RacePolicy::default(),
            WorkerId(9),
        )
        .expect("the last piece has enough time remaining to race");
        assert_eq!(race.first, WorkerId(7));
        assert_eq!(race.second, WorkerId(9));
        assert_eq!(race.range, 75_000_000..80_000_000);
    }

    #[test]
    fn custom_policy_controls_race_thresholds_ac1() {
        let map = [piece(0, 10_000_000, 0, Some(1), 1_000_000)];
        let policy = RacePolicy {
            minimum_time_remaining: std::time::Duration::from_secs(12),
            free_time_factor: 3,
        };
        assert!(next_race(&map, 10_000_000, 1, policy, WorkerId(2)).is_none());
        assert!(worth_a_race_with_policy(
            13_000_000, 1_000_000, 10_000_000, policy
        ));
        assert!(!worth_a_race(2_000_000, 1_000_000, 2_000_000));
    }

    #[test]
    fn fractional_policy_threshold_uses_the_exact_time_comparison() {
        let policy = RacePolicy {
            minimum_time_remaining: std::time::Duration::from_millis(2100),
            free_time_factor: 2,
        };
        assert!(worth_a_race_with_policy(5, 2, 5, policy));
        assert!(!worth_a_race_with_policy(4, 2, 5, policy));
    }

    #[test]
    fn records_a_race_as_overlapping_work() {
        assert_eq!(take_result(Next::Race(4..8)), (Some(4..8), true));
    }

    #[test]
    fn chooses_the_piece_with_the_most_seconds_left() {
        let map = [piece(0, 100, 0, None, 100), piece(100, 200, 10, None, 1)];
        assert_eq!(next(&map, 1, 1), Next::Take(155..200));
    }

    #[test]
    fn breaks_equal_time_ties_by_map_order() {
        let map = [piece(0, 10, 0, None, 1), piece(10, 20, 0, None, 1)];
        assert_eq!(next(&map, 1, 1), Next::Take(5..10));
    }

    #[test]
    fn uses_mean_speed_for_zero_speeds() {
        let map = [piece(0, 100, 0, None, 0), piece(100, 120, 0, Some(2), 30)];
        assert_eq!(next(&map, 0, 1), Next::Take(50..100));
    }

    #[test]
    fn estimates_unknown_piece_speed_from_other_pieces_only() {
        let map = [piece(0, 100, 0, None, 0), piece(100, 110, 0, Some(2), 30)];
        assert_eq!(next(&map, 10, 1), Next::Take(75..100));
    }

    #[test]
    fn falls_back_to_equal_speeds_when_all_measurements_are_zero() {
        let map = [piece(0, 10, 0, None, 0)];
        assert_eq!(next(&map, 0, 1), Next::Take(5..10));
    }

    #[test]
    fn ignores_completed_invalid_and_too_small_pieces() {
        let map = [
            piece(0, 10, 10, None, 1),
            piece(5, 4, 0, None, 1),
            piece(10, 10, 0, None, 1),
            piece(20, 29, 0, None, 1),
        ];
        assert_eq!(next(&map, 1, 10), Next::Nothing);
    }

    #[test]
    fn expected_missing_skips_unknown_invalid_and_completed_pieces() {
        let map = [
            piece(0, u64::MAX, 0, None, 1),
            piece(8, 7, 0, None, 1),
            piece(10, 20, 10, None, 1),
            piece(30, 40, 5, None, 1),
        ];
        assert_eq!(expected_missing(&map), vec![35..40]);
    }

    #[test]
    fn subtraction_skips_nonmatching_pieces_and_keeps_the_prefix() {
        let mut map = vec![
            piece(20, 30, 0, Some(1), 1),
            piece(40, 50, 0, None, 1),
            piece(0, 10, 8, None, 1),
            piece(0, 10, 0, None, 1),
        ];
        subtract_take(&mut map, &(5..10));
        assert_eq!(map[3].end, 5);
    }

    #[test]
    fn consumes_one_byte_and_clamps_progress_without_overflow() {
        let one_byte = [piece(4, 5, 0, None, u64::MAX)];
        assert_eq!(next(&one_byte, 1, 1), Next::Take(4..5));
        let overflowed_done = [piece(u64::MAX - 10, u64::MAX - 1, u64::MAX, None, 1)];
        assert_eq!(next(&overflowed_done, 1, 1), Next::Nothing);
    }

    #[test]
    fn averages_large_speeds_without_overflow() {
        let map = [
            piece(0, 100, 0, None, 0),
            piece(100, 101, 0, Some(1), u64::MAX),
            piece(101, 102, 0, Some(2), u64::MAX - 2),
        ];
        let result = next(&map, 0, 1);
        assert_eq!(result, Next::Take(50..100));
    }

    #[test]
    fn uses_u128_for_large_ratio_products() {
        let map = [piece(0, u64::MAX - 1, 0, None, u64::MAX)];
        let half = (u64::MAX - 1) / 2;
        assert_eq!(next(&map, u64::MAX, 1), Next::Take(half..u64::MAX - 1));
    }

    #[test]
    fn returns_nothing_for_empty_maps_and_zero_length_pieces() {
        assert_eq!(next(&[], 1, 0), Next::Nothing);
        assert_eq!(next(&[piece(0, 0, 0, None, 0)], 0, 0), Next::Nothing);
    }
}
