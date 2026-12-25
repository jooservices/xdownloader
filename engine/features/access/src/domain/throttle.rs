//! Wrong tries make the next ones wait.
//!
//! After 5 wrong tries for a name or for an address, the next try must wait 30 seconds after the
//! last wrong one; each wrong try after that doubles the wait, up to 15 minutes. A right try for
//! a name forgets the tries of the name. The tries of an address are not forgotten by it: a
//! person who owns one good account could otherwise start over after every guess at others.

use std::collections::BTreeMap;

/// Wrong tries that need no wait.
const FREE: u32 = 5;
/// The first wait, in seconds.
const FIRST: i64 = 30;
/// The longest wait, in seconds: 15 minutes.
const LONGEST: i64 = 900;
/// A key that has not been wrong for this long, in seconds, is forgotten.
const IDLE: i64 = 3600;

struct Tries {
    wrong: u32,
    last: i64,
}

/// The wrong tries of names and addresses, by key.
#[derive(Default)]
pub struct Throttle {
    tries: BTreeMap<String, Tries>,
}

/// The wait that `wrong` tries earn, in seconds; none while they are at most five.
fn pause(wrong: u32) -> Option<i64> {
    let doubled = wrong.checked_sub(FREE)?.min(5);
    Some((FIRST << doubled).min(LONGEST))
}

impl Throttle {
    /// The seconds that `key` must still wait at `now`, the longest of the keys; none when no key
    /// waits.
    #[must_use]
    pub fn wait(&self, keys: &[String], now: i64) -> Option<i64> {
        keys.iter()
            .filter_map(|key| {
                let tries = self.tries.get(key)?;
                let left = tries.last + pause(tries.wrong)? - now;
                (left > 0).then_some(left)
            })
            .max()
    }

    /// One wrong try for every key at `now`. Keys that have been quiet for an hour are forgotten.
    pub fn wrong(&mut self, keys: &[String], now: i64) {
        self.tries.retain(|_, tries| now - tries.last < IDLE);
        for key in keys {
            let tries = self.tries.entry(key.clone()).or_insert(Tries {
                wrong: 0,
                last: now,
            });
            tries.wrong = tries.wrong.saturating_add(1);
            tries.last = now;
        }
    }

    /// A right try: the key starts again.
    pub fn right(&mut self, key: &str) {
        self.tries.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Vec<String> {
        vec!["name:ann".to_string(), "address:1.2.3.4".to_string()]
    }

    #[test]
    fn four_wrong_tries_wait_for_nothing_and_the_fifth_waits_thirty_seconds() {
        let mut throttle = Throttle::default();
        for _ in 0..4 {
            throttle.wrong(&keys(), 100);
        }
        assert_eq!(throttle.wait(&keys(), 100), None);
        throttle.wrong(&keys(), 100);
        assert_eq!(throttle.wait(&keys(), 100), Some(30));
        assert_eq!(throttle.wait(&keys(), 129), Some(1));
        assert_eq!(throttle.wait(&keys(), 130), None);
    }

    #[test]
    fn the_wait_doubles_up_to_fifteen_minutes() {
        let mut throttle = Throttle::default();
        let mut seen = Vec::new();
        for _ in 0..12 {
            throttle.wrong(&keys(), 0);
            seen.push(throttle.wait(&keys(), 0));
        }
        let seconds: Vec<i64> = seen.into_iter().flatten().collect();
        assert_eq!(seconds, [30, 60, 120, 240, 480, 900, 900, 900]);
    }

    #[test]
    fn a_key_that_is_unknown_does_not_wait_and_the_longest_key_counts() {
        let mut throttle = Throttle::default();
        for _ in 0..6 {
            throttle.wrong(&["name:ann".to_string()], 0);
        }
        let both = keys();
        assert_eq!(throttle.wait(&both, 0), Some(60));
        assert_eq!(throttle.wait(&["name:bob".to_string()], 0), None);
        assert_eq!(throttle.wait(&[], 0), None);
    }

    #[test]
    fn a_right_try_forgets_one_key_only() {
        let mut throttle = Throttle::default();
        for _ in 0..5 {
            throttle.wrong(&keys(), 0);
        }
        throttle.right("name:ann");
        assert_eq!(throttle.wait(&["name:ann".to_string()], 0), None);
        assert_eq!(throttle.wait(&["address:1.2.3.4".to_string()], 0), Some(30));
    }

    #[test]
    fn a_key_that_was_quiet_for_an_hour_starts_again() {
        let mut throttle = Throttle::default();
        for _ in 0..8 {
            throttle.wrong(&keys(), 0);
        }
        throttle.wrong(&["name:bob".to_string()], 3600);
        assert_eq!(throttle.wait(&keys(), 3600), None);
        for _ in 0..4 {
            throttle.wrong(&keys(), 3600);
        }
        assert_eq!(throttle.wait(&keys(), 3600), None);
        throttle.wrong(&keys(), 3600);
        assert_eq!(throttle.wait(&keys(), 3600), Some(30));
    }

    #[test]
    fn a_huge_count_does_not_overflow() {
        let mut throttle = Throttle::default();
        throttle.tries.insert(
            "name:ann".to_string(),
            Tries {
                wrong: u32::MAX,
                last: 0,
            },
        );
        throttle.wrong(&["name:ann".to_string()], 0);
        assert_eq!(throttle.wait(&["name:ann".to_string()], 0), Some(900));
    }
}
