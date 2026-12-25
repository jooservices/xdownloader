//! Passwords: Argon2id with 19 MiB of memory, 2 rounds and 1 lane, and the rule for a new one.

use std::sync::LazyLock;

use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Argon2, Params};
use xd_core::control::{Failure, Secret};

/// The memory of one hash, in KiB: 19 MiB.
const MEMORY: u32 = 19 * 1024;
/// The rounds.
const ROUNDS: u32 = 2;
/// The lanes.
const LANES: u32 = 1;
/// A new password has at least this many characters.
pub const SHORTEST: usize = 10;

/// Argon2id with the values of this module.
fn argon() -> Argon2<'static> {
    let params =
        Params::new(MEMORY, ROUNDS, LANES, None).expect("the values are inside the limits");
    Argon2::from(params)
}

/// The hash of the password as a PHC text: `$argon2id$v=19$m=19456,t=2,p=1$<salt>$<hash>`. Every
/// call makes a new random salt.
///
/// # Errors
/// `store.failed` when the hash cannot be made.
pub fn hash(password: &Secret) -> Result<String, Failure> {
    derive(&argon(), password)
}

fn derive(argon: &Argon2<'_>, password: &Secret) -> Result<String, Failure> {
    argon
        .hash_password(password.0.as_bytes())
        .map(|hashed| hashed.to_string())
        .map_err(|_| Failure::new("store.failed"))
}

/// Is `password` the one that made `hash`? A text that is no hash is no match.
#[must_use]
pub fn verify(hash: &str, password: &Secret) -> bool {
    argon().verify_password(password.0.as_bytes(), hash).is_ok()
}

/// A hash of a password that nobody knows, so a name that does not exist costs as much time as
/// one that does.
pub fn unknown() -> &'static str {
    static HASH: LazyLock<String> = LazyLock::new(|| {
        let mut bytes = [0_u8; 16];
        getrandom::fill(&mut bytes).expect("the system gives random bytes");
        hash(&Secret(format!("{bytes:?}"))).expect("a hash can be made")
    });
    &HASH
}

/// Is `new` too weak to be the next password? It is when it is short or equals the old one.
#[must_use]
pub fn weak(new: &str, old: &str) -> bool {
    new.chars().count() < SHORTEST || new == old
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(text: &str) -> Secret {
        Secret(text.to_string())
    }

    #[test]
    fn a_hash_has_the_values_of_the_ticket() {
        let made = hash(&secret("correct horse")).unwrap();
        assert!(
            made.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{made}"
        );
    }

    #[test]
    fn the_same_password_gets_a_new_salt_every_time() {
        let one = hash(&secret("same")).unwrap();
        let two = hash(&secret("same")).unwrap();
        assert_ne!(one, two);
        assert!(verify(&one, &secret("same")));
        assert!(verify(&two, &secret("same")));
    }

    #[test]
    fn only_the_right_password_matches() {
        let made = hash(&secret("right one")).unwrap();
        assert!(verify(&made, &secret("right one")));
        assert!(!verify(&made, &secret("wrong one")));
        assert!(!verify("not a hash", &secret("right one")));
    }

    #[test]
    fn a_hash_that_cannot_be_made_is_a_failure() {
        let params = Params::new(8, 1, 1, Some(4)).unwrap();
        let broken = Argon2::new_with_secret(
            &[],
            argon2::Algorithm::Argon2id,
            argon2::Version::V0x13,
            params,
        )
        .unwrap();
        // An output of four bytes is too short for a PHC hash.
        let failure = derive(&broken, &secret("x")).unwrap_err();
        assert_eq!(failure.code, "store.failed");
    }

    #[test]
    fn the_unknown_hash_matches_nothing() {
        assert!(unknown().starts_with("$argon2id$"));
        assert!(!verify(unknown(), &secret("")));
    }

    #[test]
    fn a_weak_password_is_short_or_the_old_one() {
        assert!(weak("short", "old password"));
        assert!(weak("long enough one", "long enough one"));
        assert!(!weak("long enough one", "another one"));
        assert!(!weak("日本語のパスワードです長い", ""));
    }
}
