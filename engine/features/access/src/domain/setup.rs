//! The first user: who may create them, how long the code of the log lives, and the line that
//! carries it.

use std::net::IpAddr;
use std::time::{Duration, SystemTime, SystemTimeError, UNIX_EPOCH};

use super::password::SHORTEST;

/// How long a setup code stays valid, in seconds: 10 minutes.
pub const LIFE: i64 = 10 * 60;
/// Wrong codes before a new one is written.
pub const TRIES: i64 = 5;

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A setup code kept until it expires or its tries are spent.
pub struct Code {
    pub code: String,
    pub expires_at: i64,
    pub tries_left: i64,
}

/// What to do with the code that is stored.
pub enum Step {
    /// The code is the one that was sent, and it is still valid.
    Allow,
    /// There is no code to check.
    Refuse,
    /// The code was wrong and this many tries remain.
    Fewer(i64),
    /// The code is spent or too old: write another one.
    Renew,
}

/// Whether the password may be stored.
pub enum Choice {
    /// No password: remote sign-in stays off.
    Empty,
    /// Long enough to keep.
    Keep,
    /// Too short for a password that is set, or missing where one is required.
    Weak,
}

/// The seconds since 1970 of `since`, or 0 when the clock is before 1970.
pub fn seconds(since: Result<Duration, SystemTimeError>) -> i64 {
    since.map_or(0, |since| as_secs(since.as_secs()))
}

fn as_secs(seconds: u64) -> i64 {
    i64::try_from(seconds).unwrap_or(i64::MAX)
}

/// The seconds since 1970.
#[must_use]
pub fn clock() -> i64 {
    seconds(SystemTime::now().duration_since(UNIX_EPOCH))
}

/// Is the code still one that can be tried?
#[must_use]
pub fn alive(row: &Code, now: i64) -> bool {
    row.tries_left > 0 && now < row.expires_at
}

/// The next step for a stored code. `given` is what the caller sent.
#[must_use]
pub fn step(row: Option<&Code>, given: Option<&str>, now: i64) -> Step {
    let Some(row) = row else {
        return Step::Refuse;
    };
    if alive(row, now) && given.is_some_and(|text| same(&row.code, text)) {
        return Step::Allow;
    }
    if alive(row, now) && row.tries_left > 1 {
        return Step::Fewer(row.tries_left - 1);
    }
    Step::Renew
}

/// Does `password` meet the rule? `needs_password` is set when the caller used the code.
#[must_use]
pub fn choose(password: Option<&str>, needs_password: bool) -> Choice {
    match password {
        None | Some("") if !needs_password => Choice::Empty,
        Some(text) if text.chars().count() >= SHORTEST => Choice::Keep,
        _ => Choice::Weak,
    }
}

/// May this user sign in from `from`? A user without a password may sign in only on this computer.
/// An unknown address counts as this computer: a program on it sends none.
#[must_use]
pub fn remote_sign_in(remote: bool, from: Option<IpAddr>) -> bool {
    remote || from.is_none_or(|ip| ip.is_loopback())
}

/// The same text, compared without stopping at the first different byte.
#[must_use]
pub fn same(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    let mut diff = left.len() ^ right.len();
    for (one, other) in left.iter().zip(right.iter()) {
        diff |= usize::from(one ^ other);
    }
    diff == 0
}

/// The line the start writes into the log.
#[must_use]
pub fn message(code: &str) -> String {
    format!("setup code: {code}")
}

/// Writes the setup code where the operator of a container reads it.
pub fn announce(code: &str) {
    eprintln!("{}", message(code));
}

/// Six digits from four random bytes.
#[must_use]
pub fn code_from(bytes: [u8; 4]) -> String {
    format!("{:06}", u32::from_le_bytes(bytes) % 1_000_000)
}

/// A new setup code: six digits.
#[must_use]
pub fn new_code() -> String {
    let mut bytes = [0_u8; 4];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    code_from(bytes)
}

/// `us_` and 26 characters from `bytes`, the same alphabet as the other ids.
#[must_use]
pub fn user_id(bytes: [u8; 26]) -> String {
    let body: String = bytes
        .iter()
        .map(|byte| char::from(ALPHABET[usize::from(*byte & 31)]))
        .collect();
    format!("us_{body}")
}

/// A new id of a user.
#[must_use]
pub fn new_id() -> String {
    let mut bytes = [0_u8; 26];
    getrandom::fill(&mut bytes).expect("the system gives random bytes");
    user_id(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(code: &str, expires_at: i64, tries_left: i64) -> Code {
        Code {
            code: code.to_string(),
            expires_at,
            tries_left,
        }
    }

    #[test]
    fn the_clock_is_seconds_and_a_clock_before_1970_is_zero() {
        assert_eq!(seconds(Ok(Duration::from_secs(10))), 10);
        assert_eq!(seconds(Err(early())), 0);
        assert_eq!(as_secs(u64::MAX), i64::MAX);
        assert!(clock() > 1_700_000_000);
    }

    fn early() -> SystemTimeError {
        UNIX_EPOCH.duration_since(SystemTime::now()).unwrap_err()
    }

    #[test]
    fn a_code_is_alive_while_it_has_a_try_and_time_left() {
        let code = row("482917", 100, 1);
        assert!(alive(&code, 99));
        assert!(!alive(&code, 100));
        assert!(!alive(&row("482917", 100, 0), 99));
    }

    #[test]
    fn the_right_code_is_allowed_and_a_missing_code_is_refused() {
        let code = row("482917", 100, 5);
        assert!(matches!(step(None, Some("482917"), 1), Step::Refuse));
        assert!(matches!(step(Some(&code), Some("482917"), 50), Step::Allow));
    }

    #[test]
    fn a_wrong_code_spends_a_try_until_the_last_one() {
        let code = row("482917", 100, 5);
        assert!(matches!(
            step(Some(&code), Some("000000"), 50),
            Step::Fewer(4)
        ));
        assert!(matches!(step(Some(&code), None, 50), Step::Fewer(4)));
        assert!(matches!(
            step(Some(&row("482917", 100, 1)), Some("000000"), 50),
            Step::Renew
        ));
    }

    #[test]
    fn an_old_code_is_replaced_even_when_it_matches() {
        assert!(matches!(
            step(Some(&row("482917", 10, 5)), Some("482917"), 10),
            Step::Renew
        ));
    }

    #[test]
    fn no_password_is_empty_here_and_weak_from_another_device() {
        assert!(matches!(choose(None, false), Choice::Empty));
        assert!(matches!(choose(Some(""), false), Choice::Empty));
        assert!(matches!(choose(None, true), Choice::Weak));
        assert!(matches!(choose(Some(""), true), Choice::Weak));
    }

    #[test]
    fn a_short_password_is_weak() {
        assert!(matches!(choose(Some("short"), false), Choice::Weak));
        assert!(matches!(choose(Some("short"), true), Choice::Weak));
        assert!(matches!(choose(Some("123456789"), true), Choice::Weak));
    }

    #[test]
    fn a_long_password_is_kept() {
        assert!(matches!(
            choose(Some("mot hai ba bon"), false),
            Choice::Keep
        ));
        assert!(matches!(choose(Some("mot hai ba bon"), true), Choice::Keep));
        assert!(matches!(choose(Some("1234567890"), true), Choice::Keep));
    }

    #[test]
    fn only_a_user_with_a_password_signs_in_from_another_device() {
        let here = Some(IpAddr::from([127, 0, 0, 1]));
        let there = Some(IpAddr::from([192, 168, 1, 5]));
        assert!(remote_sign_in(true, there));
        assert!(remote_sign_in(false, None));
        assert!(remote_sign_in(false, here));
        assert!(remote_sign_in(
            false,
            Some(IpAddr::from([0, 0, 0, 0, 0, 0, 0, 1]))
        ));
        assert!(!remote_sign_in(false, there));
    }

    #[test]
    fn the_same_text_matches_and_a_different_length_does_not() {
        assert!(same("482917", "482917"));
        assert!(!same("482917", "482918"));
        assert!(!same("482917", "4829171"));
        assert!(same("", ""));
    }

    #[test]
    fn the_log_line_is_the_setup_code() {
        assert_eq!(message("482917"), "setup code: 482917");
        announce("482917");
    }

    #[test]
    fn a_code_is_six_digits_and_an_id_starts_with_us() {
        assert_eq!(code_from([0, 0, 0, 0]), "000000");
        assert_eq!(code_from([0x65, 0x5E, 0x07, 0x00]), "482917");
        let code = new_code();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|byte| byte.is_ascii_digit()));
        let id = new_id();
        assert!(id.starts_with("us_"));
        assert_eq!(id.len(), 29);
        assert_eq!(user_id([0; 26]), format!("us_{}", "0".repeat(26)));
    }
}
