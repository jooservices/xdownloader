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

/// The download order used by [`next_in_order`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// Download pieces in fastest-completion order (the default speed-based planner).
    Fastest,
    /// Download the leading `head` bytes and trailing `tail` bytes first, then proceed in byte
    /// order so media files can be previewed early.
    InOrder {
        /// Leading bytes from offset 0 to complete before the body.
        head: u64,
        /// Trailing bytes at the end of the file to complete before the body.
        tail: u64,
    },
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

/// Selects the next range in either fastest or head-and-tail-first sequential order.
pub fn next_in_order(map: &[Piece], order: &Order, free_speed: u64) -> Next {
    next_in_order_with_policy(
        map,
        order,
        free_speed,
        DEFAULT_MIN_SPLIT,
        RacePolicy::default(),
    )
}

/// Selects the next range in the given order using caller-supplied split and race settings.
pub fn next_in_order_with_policy(
    map: &[Piece],
    order: &Order,
    free_speed: u64,
    min_split: u64,
    policy: RacePolicy,
) -> Next {
    match *order {
        Order::Fastest => next_with_policy(map, free_speed, min_split, policy),
        Order::InOrder { head, tail } => {
            in_order_next(map, head, tail, free_speed, min_split, policy)
        }
    }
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
    measured_mean_speed(map, excluded).unwrap_or(1)
}

fn measured_mean_speed(map: &[Piece], excluded: Option<usize>) -> Option<u64> {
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
}

fn in_order_next(
    map: &[Piece],
    head: u64,
    tail: u64,
    free_speed: u64,
    min_split: u64,
    policy: RacePolicy,
) -> Next {
    let Some(file_end) = known_file_end(map) else {
        return Next::Nothing;
    };
    let head_end = head.min(file_end);
    let tail_start = file_end.saturating_sub(tail).max(head_end);
    let head_zone = 0..head_end;
    let tail_zone = tail_start..file_end;
    let body_zone = head_end..tail_start;

    if let Some(range) = take_in_zone(map, &head_zone, free_speed, min_split, None) {
        return Next::Take(range);
    }
    if let Some(range) = take_in_zone(map, &tail_zone, free_speed, min_split, None) {
        return Next::Take(range);
    }
    if has_missing_in_zone(map, &head_zone) || has_missing_in_zone(map, &tail_zone) {
        return race_in_zone(map, &head_zone, free_speed, policy)
            .or_else(|| race_in_zone(map, &tail_zone, free_speed, policy))
            .map_or(Next::Nothing, Next::Race);
    }
    let body_window = head.max(min_split.max(1));
    if let Some(range) = take_in_zone(map, &body_zone, free_speed, min_split, Some(body_window)) {
        return Next::Take(range);
    }
    race_in_zone(map, &body_zone, free_speed, policy).map_or(Next::Nothing, Next::Race)
}

fn known_file_end(map: &[Piece]) -> Option<u64> {
    map.iter()
        .filter(|piece| piece.end != u64::MAX && piece.end > piece.start)
        .map(|piece| piece.end)
        .max()
}

fn zone_overlap(piece: &Piece, zone: &Range<u64>) -> Option<Range<u64>> {
    let missing = missing_range(piece)?;
    let start = missing.start.max(zone.start);
    let end = missing.end.min(zone.end);
    (start < end).then_some(start..end)
}

fn has_missing_in_zone(map: &[Piece], zone: &Range<u64>) -> bool {
    map.iter().any(|piece| zone_overlap(piece, zone).is_some())
}

fn earliest_unowned_overlap(map: &[Piece], zone: &Range<u64>) -> Option<(usize, Range<u64>)> {
    let mut best: Option<(usize, Range<u64>)> = None;
    for (index, piece) in map.iter().enumerate() {
        if piece.worker.is_some() {
            continue;
        }
        if let Some(overlap) = zone_overlap(piece, zone)
            && best
                .as_ref()
                .is_none_or(|(_, current)| overlap.start < current.start)
        {
            best = Some((index, overlap));
        }
    }
    best
}

fn take_in_zone(
    map: &[Piece],
    zone: &Range<u64>,
    free_speed: u64,
    min_split: u64,
    max_window: Option<u64>,
) -> Option<Range<u64>> {
    let (index, overlap) = earliest_unowned_overlap(map, zone)?;
    let (piece_speed, effective_free) = in_order_speeds(map, index, free_speed);
    let take_len = in_order_take_length(
        overlap.end - overlap.start,
        effective_free,
        piece_speed,
        min_split,
        max_window,
    );
    Some(overlap.start..overlap.start + take_len)
}

fn in_order_speeds(map: &[Piece], index: usize, free_speed: u64) -> (u64, u64) {
    let measured_piece = map[index].bytes_per_sec;
    let fallback = free_speed.max(1);
    let piece_speed = if measured_piece == 0 {
        measured_mean_speed(map, Some(index)).unwrap_or(fallback)
    } else {
        measured_piece
    };
    let effective_free = if free_speed == 0 {
        measured_mean_speed(map, None).unwrap_or(1)
    } else {
        free_speed
    };
    (piece_speed, effective_free)
}

fn in_order_take_length(
    length: u64,
    free_speed: u64,
    piece_speed: u64,
    min_split: u64,
    max_window: Option<u64>,
) -> u64 {
    let min_piece = min_split.max(1);
    if length < min_piece.saturating_mul(2) {
        return length;
    }
    let basis = max_window.map_or(length, |window| length.min(window));
    let split = split_length(basis, free_speed, piece_speed);
    split.max(min_piece).min(length - min_piece)
}

fn owned_missing_in_zone(piece: &Piece, zone: &Range<u64>) -> Option<Range<u64>> {
    piece.worker?;
    let missing = missing_range(piece)?;
    let start = missing.start.max(zone.start);
    let end = missing.end.min(zone.end);
    (start < end).then_some(missing)
}

fn race_in_zone(
    map: &[Piece],
    zone: &Range<u64>,
    free_speed: u64,
    policy: RacePolicy,
) -> Option<Range<u64>> {
    let mut best: Option<Range<u64>> = None;
    for (index, piece) in map.iter().enumerate() {
        let Some(range) = owned_missing_in_zone(piece, zone) else {
            continue;
        };
        let (piece_speed, effective_free) = in_order_speeds(map, index, free_speed);
        if worth_a_race_with_policy(range.end - range.start, piece_speed, effective_free, policy)
            && best
                .as_ref()
                .is_none_or(|current| range.start < current.start)
        {
            best = Some(range);
        }
    }
    best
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
        DEFAULT_MIN_SPLIT, Next, Order, Piece, RacePolicy, WorkerId, next, next_in_order,
        next_in_order_with_policy, next_race, worth_a_race, worth_a_race_with_policy,
    };
    use std::ops::Range;

    const MIB: u64 = 1024 * 1024;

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

    fn claim_piece(map: &mut Vec<Piece>, range: Range<u64>, worker: WorkerId, speed: u64) {
        let index = map
            .iter()
            .position(|piece| piece.worker.is_none() && piece.end >= range.end)
            .expect("Take must lie within one unowned piece");
        let existing = map.remove(index);
        assert!(existing.start <= range.start && range.end <= existing.end);
        assert_eq!(existing.done, 0);
        if existing.start < range.start {
            map.push(piece(existing.start, range.start, 0, None, 0));
        }
        map.push(Piece {
            start: range.start,
            end: range.end,
            done: 0,
            worker: Some(worker),
            bytes_per_sec: speed,
        });
        if range.end < existing.end {
            map.push(piece(range.end, existing.end, 0, None, 0));
        }
        map.sort_by_key(|part| part.start);
    }

    fn range_complete(map: &[Piece], target: &Range<u64>) -> bool {
        let completed: Vec<Range<u64>> = map
            .iter()
            .filter_map(|piece| {
                let done_end = piece.start.saturating_add(piece.done).min(piece.end);
                let start = piece.start.max(target.start);
                let end = done_end.min(target.end);
                (start < end).then_some(start..end)
            })
            .collect();
        let merged = merge_adjacent(completed);
        merged.len() == 1 && merged[0] == *target
    }

    fn priority_zones(file_size: u64, head: u64, tail: u64) -> (Range<u64>, Range<u64>) {
        let head_end = head.min(file_size);
        let tail_start = file_size.saturating_sub(tail).max(head_end);
        (0..head_end, tail_start..file_size)
    }

    fn priority_complete(map: &[Piece], head: &Range<u64>, tail: &Range<u64>) -> bool {
        let head_ok = head.is_empty() || range_complete(map, head);
        let tail_ok = tail.is_empty() || range_complete(map, tail);
        head_ok && tail_ok
    }

    fn dispatch_idle_workers(
        map: &mut Vec<Piece>,
        busy: &mut [Option<Range<u64>>],
        order: Order,
        step_bytes: u64,
        zones: &(Range<u64>, Range<u64>),
        requests: &mut Vec<(Range<u64>, bool)>,
    ) {
        for (slot, active) in busy.iter_mut().enumerate() {
            if active.is_some() {
                continue;
            }
            if let Next::Take(range) = next_in_order(map, &order, step_bytes) {
                let done = priority_complete(map, &zones.0, &zones.1);
                requests.push((range.clone(), done));
                claim_piece(map, range.clone(), WorkerId(slot as u32), step_bytes);
                *active = Some(range);
            }
        }
    }

    fn advance_busy_workers(map: &mut [Piece], busy: &mut [Option<Range<u64>>], step_bytes: u64) {
        for (slot, active) in busy.iter_mut().enumerate() {
            let Some(range) = active.clone() else {
                continue;
            };
            let entry = map
                .iter_mut()
                .find(|p| p.worker == Some(WorkerId(slot as u32)) && p.start == range.start)
                .expect("active worker owns its piece");
            entry.done = entry
                .done
                .saturating_add(step_bytes)
                .min(entry.end - entry.start);
            if entry.done == entry.end - entry.start {
                entry.worker = None;
                *active = None;
            }
        }
    }

    fn simulate_in_order(
        file_size: u64,
        head: u64,
        tail: u64,
        connections: u32,
        step_bytes: u64,
    ) -> (Vec<Piece>, Vec<(Range<u64>, bool)>) {
        let order = Order::InOrder { head, tail };
        let mut map = vec![piece(0, file_size, 0, None, 0)];
        let mut busy: Vec<Option<Range<u64>>> = vec![None; connections as usize];
        let mut requests = Vec::new();
        let zones = priority_zones(file_size, head, tail);

        for _ in 0..10_000 {
            dispatch_idle_workers(
                &mut map,
                &mut busy,
                order,
                step_bytes,
                &zones,
                &mut requests,
            );
            if busy.iter().all(Option::is_none) {
                break;
            }
            advance_busy_workers(&mut map, &mut busy, step_bytes);
        }
        (map, requests)
    }

    #[test]
    fn in_order_completes_head_and_tail_before_requesting_past_16_mib_ac1() {
        let size = 100 * MIB;
        let (map, requests) = simulate_in_order(size, 8 * MIB, 2 * MIB, 4, MIB);
        assert!(range_complete(&map, &(0..size)));

        for (range, priority_done) in &requests {
            if range.start >= 16 * MIB && range.end <= 98 * MIB {
                assert!(
                    *priority_done,
                    "requested {range:?} before 0..8 MiB and 98..100 MiB were complete"
                );
            }
        }

        let body_starts: Vec<u64> = requests
            .iter()
            .filter(|(r, _)| r.start >= 8 * MIB && r.end <= 98 * MIB)
            .map(|(r, _)| r.start)
            .collect();
        assert!(!body_starts.is_empty());
        assert!(body_starts.windows(2).all(|pair| pair[0] < pair[1]));

        let all_ranges: Vec<Range<u64>> = requests.into_iter().map(|(r, _)| r).collect();
        assert_eq!(merge_adjacent(all_ranges), vec![0..size]);
    }

    #[test]
    fn in_order_does_not_break_non_ranged_or_fastest_path_ac2() {
        let unknown_unowned = [piece(0, u64::MAX, 0, None, 0)];
        let unknown_owned = [piece(0, u64::MAX, 4096, Some(1), 500_000)];
        let order = Order::InOrder {
            head: 8 * MIB,
            tail: 2 * MIB,
        };
        assert_eq!(
            next_in_order(&unknown_unowned, &order, 10 * MIB),
            Next::Nothing
        );
        assert_eq!(
            next_in_order(&unknown_owned, &order, 10 * MIB),
            Next::Nothing
        );
        assert_eq!(
            next_in_order(&unknown_owned, &Order::Fastest, 10 * MIB),
            Next::Nothing
        );

        let known_single = [piece(0, 100 * MIB, 0, Some(1), 5 * MIB)];
        assert_eq!(next_in_order(&known_single, &order, 5 * MIB), Next::Nothing);

        let normal_map = [
            piece(0, 100 * MIB, 0, None, 10 * MIB),
            piece(100 * MIB, 200 * MIB, 90 * MIB, Some(2), 10 * MIB),
        ];
        assert_eq!(
            next_in_order(&normal_map, &Order::Fastest, 10 * MIB),
            next(&normal_map, 10 * MIB, DEFAULT_MIN_SPLIT)
        );
    }

    #[test]
    fn in_order_supports_eight_connections_and_custom_head_tail() {
        let size = 40 * MIB;
        let (map, requests) = simulate_in_order(size, 4 * MIB, 3 * MIB, 8, MIB);
        assert!(range_complete(&map, &(0..size)));

        for (range, priority_done) in &requests {
            if range.start >= 4 * MIB && range.end <= 37 * MIB {
                assert!(
                    *priority_done,
                    "body range {range:?} requested before head/tail"
                );
            }
        }
        let body_starts: Vec<u64> = requests
            .iter()
            .filter(|(r, _)| r.start >= 4 * MIB && r.end <= 37 * MIB)
            .map(|(r, _)| r.start)
            .collect();
        assert!(body_starts.windows(2).all(|pair| pair[0] < pair[1]));

        let (seq_map, _) = simulate_in_order(12 * MIB, 0, 0, 4, MIB);
        assert!(range_complete(&seq_map, &(0..12 * MIB)));
    }

    #[test]
    fn in_order_splits_by_measured_speed() {
        let order = Order::InOrder {
            head: 8 * MIB,
            tail: 2 * MIB,
        };
        let fast_free = [piece(0, 100 * MIB, 0, None, 2 * MIB)];
        assert_eq!(
            next_in_order(&fast_free, &order, 6 * MIB),
            Next::Take(0..6 * MIB)
        );

        let slow_free = [piece(0, 100 * MIB, 0, None, 6 * MIB)];
        assert_eq!(
            next_in_order(&slow_free, &order, 2 * MIB),
            Next::Take(0..2 * MIB)
        );

        let estimated = [
            piece(0, 8 * MIB, 0, None, 0),
            piece(8 * MIB, 10 * MIB, 0, Some(1), 3 * MIB),
        ];
        assert_eq!(
            next_in_order(&estimated, &order, MIB),
            Next::Take(0..2 * MIB)
        );
        assert_eq!(next_in_order(&estimated, &order, 0), Next::Take(0..4 * MIB));

        let unmeasured = [piece(0, 100 * MIB, 0, None, 0)];
        assert_eq!(
            next_in_order(&unmeasured, &order, 0),
            Next::Take(0..4 * MIB)
        );
        assert_eq!(
            next_in_order(&unmeasured, &order, 10 * MIB),
            Next::Take(0..4 * MIB)
        );

        let body_fast = [
            piece(0, 8 * MIB, 8 * MIB, None, 0),
            piece(8 * MIB, 98 * MIB, 0, None, 2 * MIB),
            piece(98 * MIB, 100 * MIB, 2 * MIB, None, 0),
        ];
        assert_eq!(
            next_in_order(&body_fast, &order, 6 * MIB),
            Next::Take(8 * MIB..14 * MIB)
        );
    }

    #[test]
    fn in_order_races_slow_head_tail_and_body_workers() {
        let order = Order::InOrder {
            head: 8 * MIB,
            tail: 2 * MIB,
        };
        let slow_head = [
            piece(4 * MIB, 8 * MIB, 0, Some(2), 100_000),
            piece(0, 4 * MIB, 0, Some(1), 100_000),
            piece(8 * MIB, 98 * MIB, 0, None, 0),
            piece(98 * MIB, 100 * MIB, 2 * MIB, None, 0),
        ];
        assert_eq!(
            next_in_order(&slow_head, &order, 5 * MIB),
            Next::Race(0..4 * MIB)
        );

        let fresh_head = [
            piece(0, 8 * MIB, 0, Some(1), 0),
            piece(8 * MIB, 98 * MIB, 0, None, 0),
            piece(98 * MIB, 100 * MIB, 2 * MIB, None, 0),
        ];
        assert_eq!(next_in_order(&fresh_head, &order, 10 * MIB), Next::Nothing);

        let slow_tail = [
            piece(0, 8 * MIB, 8 * MIB, None, 0),
            piece(8 * MIB, 98 * MIB, 0, None, 0),
            piece(98 * MIB, 100 * MIB, 0, Some(3), 100_000),
        ];
        assert_eq!(
            next_in_order(&slow_tail, &order, 5 * MIB),
            Next::Race(98 * MIB..100 * MIB)
        );

        let slow_body = [
            piece(0, 8 * MIB, 8 * MIB, None, 0),
            piece(8 * MIB, 50 * MIB, 0, Some(4), 100_000),
            piece(50 * MIB, 98 * MIB, 0, Some(5), 100_000),
            piece(98 * MIB, 100 * MIB, 2 * MIB, None, 0),
        ];
        assert_eq!(
            next_in_order(&slow_body, &order, 5 * MIB),
            Next::Race(8 * MIB..50 * MIB)
        );
        let slow_body_reversed = [
            piece(0, 8 * MIB, 8 * MIB, None, 0),
            piece(50 * MIB, 98 * MIB, 0, Some(5), 100_000),
            piece(8 * MIB, 50 * MIB, 0, Some(4), 100_000),
            piece(98 * MIB, 100 * MIB, 2 * MIB, None, 0),
        ];
        assert_eq!(
            next_in_order(&slow_body_reversed, &order, 5 * MIB),
            Next::Race(8 * MIB..50 * MIB)
        );
        assert!(!worth_a_race(0, 100, 1000));
        assert!(!worth_a_race(1000, 0, 1000));
        assert!(!worth_a_race(1000, 100, 0));

        let strict = RacePolicy {
            minimum_time_remaining: std::time::Duration::from_secs(600),
            free_time_factor: 100,
        };
        assert_eq!(
            next_in_order_with_policy(&slow_body, &order, 5 * MIB, DEFAULT_MIN_SPLIT, strict),
            Next::Nothing
        );
    }

    #[test]
    fn in_order_handles_edge_zone_sizes_and_unsorted_maps() {
        let small_file = [piece(0, 500, 0, None, 0)];
        let small_order = Order::InOrder {
            head: 100,
            tail: 50,
        };
        assert_eq!(
            next_in_order(&small_file, &small_order, 1000),
            Next::Take(0..100)
        );

        let overlapping_zones = [piece(0, 5 * MIB, 0, None, 0)];
        let big_order = Order::InOrder {
            head: 8 * MIB,
            tail: 2 * MIB,
        };
        assert_eq!(
            next_in_order(&overlapping_zones, &big_order, MIB),
            Next::Take(0..(5 * MIB) / 2)
        );

        let tail_only = Order::InOrder {
            head: 0,
            tail: 2 * MIB,
        };
        let full = [piece(0, 10 * MIB, 0, None, 0)];
        assert_eq!(
            next_in_order(&full, &tail_only, MIB),
            Next::Take(8 * MIB..9 * MIB)
        );

        let head_only = Order::InOrder {
            head: 2 * MIB,
            tail: 0,
        };
        let head_done = [
            piece(0, 2 * MIB, 2 * MIB, None, 0),
            piece(2 * MIB, 10 * MIB, 0, None, 0),
        ];
        assert_eq!(
            next_in_order(&head_done, &head_only, MIB),
            Next::Take(2 * MIB..3 * MIB)
        );

        let sequential = Order::InOrder { head: 0, tail: 0 };
        assert_eq!(next_in_order(&full, &sequential, MIB), Next::Take(0..MIB));

        let unsorted = [
            piece(4 * MIB, 8 * MIB, 0, None, 0),
            piece(0, 4 * MIB, 2 * MIB, None, 0),
            piece(6 * MIB, 8 * MIB, 0, None, 0),
            piece(8 * MIB, 10 * MIB, 0, None, 0),
        ];
        assert_eq!(
            next_in_order(&unsorted, &big_order, MIB),
            Next::Take(2 * MIB..3 * MIB)
        );

        let empty: [Piece; 0] = [];
        assert_eq!(next_in_order(&empty, &big_order, MIB), Next::Nothing);
        assert_eq!(
            next_in_order(
                &[piece(0, 10 * MIB, 10 * MIB, None, 0)],
                &Order::InOrder {
                    head: u64::MAX,
                    tail: u64::MAX,
                },
                MIB,
            ),
            Next::Nothing
        );
        assert_eq!(
            next_in_order_with_policy(
                &[piece(0, 10, 0, None, 0)],
                &Order::InOrder { head: 0, tail: 0 },
                1,
                0,
                RacePolicy::default(),
            ),
            Next::Take(0..1)
        );
    }
}
