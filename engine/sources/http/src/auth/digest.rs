//! Digest authentication for MD5 and SHA-256 with `qop=auth`.
use super::{Authenticate, parameters};
use md5::{Digest as HashDigest, Md5};
use sha2::Sha256;
use std::{
    collections::{HashMap, hash_map::RandomState},
    hash::BuildHasher,
    sync::{Arc, Mutex},
};
use xd_core::control::Secret;

#[derive(Clone, Copy)]
enum Algorithm {
    Md5,
    Sha256,
}

/// Answers one Digest challenge. The first nonce count is one; the source remembers a refusal
/// and will not create another answer for that origin and password.
pub struct Digest {
    answered: bool,
    counts: Arc<NonceCounts>,
    origin: String,
}

/// Per-source nonce counts, keyed by a process-random hash of the origin and credentials.
pub(crate) struct NonceCounts {
    random: RandomState,
    seen: Mutex<HashMap<u64, u32>>,
}

impl NonceCounts {
    pub(crate) fn new() -> Self {
        Self {
            random: RandomState::new(),
            seen: Mutex::new(HashMap::new()),
        }
    }

    fn next(
        &self,
        origin: &str,
        challenge: &Challenge,
        user: &str,
        secret: &Secret,
    ) -> Option<u32> {
        let key = self.random.hash_one((
            origin,
            challenge.realm.as_str(),
            challenge.nonce.as_str(),
            user,
            secret.0.as_str(),
        ));
        let mut seen = self
            .seen
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = seen
            .get(&key)
            .map_or(Some(1), |previous| previous.checked_add(1))?;
        seen.insert(key, count);
        Some(count)
    }
}

impl Digest {
    /// Starts a fresh one-answer authenticator.
    pub fn new() -> Self {
        Self::for_origin(Arc::new(NonceCounts::new()), String::new())
    }

    pub(crate) fn for_origin(counts: Arc<NonceCounts>, origin: String) -> Self {
        Self {
            answered: false,
            counts,
            origin,
        }
    }

    pub(crate) fn supports(challenge: &str) -> bool {
        read_challenge(challenge).is_some()
    }
}

impl Default for Digest {
    fn default() -> Self {
        Self::new()
    }
}

impl Authenticate for Digest {
    fn answer(
        &mut self,
        challenge: &str,
        method: &str,
        uri: &str,
        user: &str,
        secret: &Secret,
    ) -> Option<String> {
        if self.answered {
            return None;
        }
        self.answered = true;
        let challenge = read_challenge(challenge)?;
        (!user.is_empty()).then_some(())?;
        let nonce_count = if challenge.qop.is_some() {
            Some(self.counts.next(&self.origin, &challenge, user, secret)?)
        } else {
            None
        };
        let seed = self.counts.random.hash_one((
            self.origin.as_str(),
            challenge.nonce.as_str(),
            method,
            uri,
            user,
            secret.0.as_str(),
            nonce_count,
        ));
        Some(header(
            challenge,
            method,
            uri,
            user,
            secret,
            nonce_count,
            seed,
        ))
    }
}

struct Challenge {
    realm: String,
    nonce: String,
    opaque: Option<String>,
    algorithm: Algorithm,
    qop: Option<&'static str>,
}

fn read_challenge(text: &str) -> Option<Challenge> {
    let (scheme, raw) = text.trim().split_once(char::is_whitespace)?;
    if !scheme.eq_ignore_ascii_case("Digest") {
        return None;
    }
    let values = parameters(raw.trim())?;
    let realm = values.get("realm")?.clone();
    let nonce = values.get("nonce")?.clone();
    if nonce.is_empty()
        || values
            .get("userhash")
            .is_some_and(|value| value.eq_ignore_ascii_case("true"))
    {
        return None;
    }
    let algorithm = match values.get("algorithm").map_or("MD5", String::as_str) {
        value if value.eq_ignore_ascii_case("MD5") => Algorithm::Md5,
        value if value.eq_ignore_ascii_case("SHA-256") => Algorithm::Sha256,
        _ => return None,
    };
    let qop = values.get("qop").map(|value| {
        value
            .split(',')
            .any(|item| item.trim().eq_ignore_ascii_case("auth"))
    });
    if qop == Some(false) {
        return None;
    }
    Some(Challenge {
        realm,
        nonce,
        opaque: values.get("opaque").cloned(),
        algorithm,
        qop: qop.map(|_| "auth"),
    })
}

fn header(
    challenge: Challenge,
    method: &str,
    uri: &str,
    user: &str,
    secret: &Secret,
    nonce_count: Option<u32>,
    seed: u64,
) -> String {
    let ha1 = hash(
        challenge.algorithm,
        &format!("{user}:{}:{}", challenge.realm, secret.0),
    );
    let ha2 = hash(challenge.algorithm, &format!("{method}:{uri}"));
    let cnonce = format!("{seed:016x}");
    let (response, quality) = match challenge.qop {
        Some(qop) => (
            hash(
                challenge.algorithm,
                &format!(
                    "{ha1}:{}:{:08x}:{cnonce}:{qop}:{ha2}",
                    challenge.nonce,
                    nonce_count.unwrap_or(1),
                ),
            ),
            format!(
                ", qop={qop}, nc={:08x}, cnonce=\"{cnonce}\"",
                nonce_count.unwrap_or(1),
            ),
        ),
        None => (
            hash(
                challenge.algorithm,
                &format!("{ha1}:{}:{ha2}", challenge.nonce),
            ),
            String::new(),
        ),
    };
    let mut value = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", response=\"{}\", algorithm={}{}",
        quoted(user),
        quoted(&challenge.realm),
        quoted(&challenge.nonce),
        quoted(uri),
        response,
        algorithm_name(challenge.algorithm),
        quality,
    );
    if let Some(opaque) = challenge.opaque {
        value.push_str(&format!(", opaque=\"{}\"", quoted(&opaque)));
    }
    value
}

fn quoted(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn algorithm_name(algorithm: Algorithm) -> &'static str {
    match algorithm {
        Algorithm::Md5 => "MD5",
        Algorithm::Sha256 => "SHA-256",
    }
}

fn hash(algorithm: Algorithm, value: &str) -> String {
    let bytes = match algorithm {
        Algorithm::Md5 => Md5::digest(value.as_bytes()).to_vec(),
        Algorithm::Sha256 => Sha256::digest(value.as_bytes()).to_vec(),
    };
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_md5_and_sha256_with_nonce_count_and_opaque() {
        for (algorithm, expected) in [("MD5", Algorithm::Md5), ("SHA-256", Algorithm::Sha256)] {
            let challenge = format!(
                "Digest realm=\"realm\", nonce=\"nonce\", qop=\"auth,auth-int\", algorithm={algorithm}, opaque=\"opaque\""
            );
            let header = Digest::new()
                .answer(
                    &challenge,
                    "GET",
                    "/file",
                    "alice",
                    &Secret("pass".to_owned()),
                )
                .unwrap();
            let values = parameters(header.strip_prefix("Digest ").unwrap()).unwrap();
            let ha1 = hash(expected, "alice:realm:pass");
            let ha2 = hash(expected, "GET:/file");
            let response = hash(
                expected,
                &format!(
                    "{ha1}:nonce:{}:{}:auth:{ha2}",
                    values["nc"], values["cnonce"]
                ),
            );
            assert_eq!(values["response"], response);
            assert_eq!(values["nc"], "00000001");
            assert_eq!(values["opaque"], "opaque");
            assert_eq!(values["algorithm"], algorithm);
        }
    }

    #[test]
    fn answers_legacy_digest_without_qop() {
        let challenge = "Digest realm=\"realm\", nonce=\"nonce\", algorithm=MD5";
        let header = Digest::new()
            .answer(challenge, "GET", "/", "alice", &Secret("pass".to_owned()))
            .unwrap();
        let values = parameters(header.strip_prefix("Digest ").unwrap()).unwrap();
        let ha1 = hash(Algorithm::Md5, "alice:realm:pass");
        let ha2 = hash(Algorithm::Md5, "GET:/");
        assert_eq!(
            values["response"],
            hash(Algorithm::Md5, &format!("{ha1}:nonce:{ha2}"))
        );
        assert!(!values.contains_key("nc"));
    }

    #[test]
    fn counts_nonce_uses_across_authenticators_for_one_origin() {
        let counts = Arc::new(NonceCounts::new());
        let challenge = "Digest realm=\"realm\", nonce=\"nonce\", qop=\"auth\"";
        for expected in ["00000001", "00000002"] {
            let mut auth =
                Digest::for_origin(Arc::clone(&counts), "https://example.test".to_owned());
            let header = auth
                .answer(
                    challenge,
                    "GET",
                    "/file",
                    "alice",
                    &Secret("pass".to_owned()),
                )
                .unwrap();
            let values = parameters(header.strip_prefix("Digest ").unwrap()).unwrap();
            assert_eq!(values["nc"], expected);
        }
    }

    #[test]
    fn refuses_unsupported_challenges_and_a_second_answer() {
        let secret = Secret("pass".to_owned());
        assert!(
            Digest::new()
                .answer(
                    "Digest realm=\"x\", nonce=\"n\", qop=\"auth-int\"",
                    "GET",
                    "/",
                    "alice",
                    &secret,
                )
                .is_none()
        );
        let mut auth = Digest::new();
        let challenge = "Digest realm=\"x\", nonce=\"n\", qop=\"auth\"";
        assert!(
            auth.answer(challenge, "GET", "/", "alice", &secret)
                .is_some()
        );
        assert!(
            auth.answer(challenge, "GET", "/", "alice", &secret)
                .is_none()
        );
    }
}
