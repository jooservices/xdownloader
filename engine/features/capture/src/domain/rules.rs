//! The signed rule file: what it holds and the fixed order of the checks. No clock, no store, no network.
use std::collections::BTreeSet;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minisign_verify::{PublicKey, Signature};
use serde::Deserialize;
use xd_core::control::Failure;

use crate::domain::policy::{CaptureRule, parse_timestamp, valid_site, valid_type};

/// The most bytes of the rule file (and of its signature) that are accepted.
pub const MAX_BYTES: usize = 1_000_000;
/// The most rules in one file.
pub const MAX_RULES: usize = 1000;
/// The public key built into the app. Empty until the owner has decided who holds the key.
pub const BUILT_IN_KEY: Option<&str> = None;

/// The rule file, exactly these fields; any other field is refused.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleFile {
    /// A whole number from 1; a higher number is a newer file.
    pub sequence: u64,
    /// RFC 3339 in UTC; the file is not used after this moment.
    pub expires: String,
    /// Key ids (16 hexadecimal characters) that are taken out of use.
    pub revoked_keys: Vec<String>,
    /// The rules for sites.
    pub rules: Vec<CaptureRule>,
}

/// What the store holds of the last good file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stored {
    /// The sequence of the file in use; none when no file was accepted yet.
    pub sequence: Option<u64>,
    /// The bytes of the file in use.
    pub body: Vec<u8>,
    /// Key ids that are revoked for ever, in upper case.
    pub revoked: BTreeSet<String>,
}

/// The verdict on a file that passed every check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Checked {
    /// The same bytes as the stored file: the normal answer of every day.
    Current,
    /// A file to take into use.
    New {
        /// The parsed file.
        file: RuleFile,
        /// The id of the key that signed it, in upper case.
        signer: String,
    },
}

fn signature_failure() -> Failure {
    Failure::new("rules.signature")
}

fn invalid(field: &str) -> Failure {
    Failure::new("rules.invalid").with("field", field)
}

/// The keys to trust: [`BUILT_IN_KEY`] first, then the configured keys. A key that cannot be read is left out.
#[must_use]
pub fn trusted(configured: &[String]) -> Vec<String> {
    BUILT_IN_KEY
        .map(str::to_owned)
        .iter()
        .chain(configured)
        .filter(|key| key_id(key).is_some())
        .cloned()
        .collect()
}

/// The bytes of a minisign line: the algorithm (2 bytes), the key id (8 bytes) and the rest.
fn raw(line: &str) -> Option<Vec<u8>> {
    STANDARD
        .decode(line.trim())
        .ok()
        .filter(|bytes| bytes.len() >= 10)
}

/// Minisign shows the 8 bytes after the algorithm in reverse order, in upper case.
fn id_of(bytes: &[u8]) -> String {
    bytes[2..10]
        .iter()
        .rev()
        .map(|byte| format!("{byte:02X}"))
        .collect()
}

/// The base64 line of a key: the text of a `.pub` file or only its second line.
fn key_line(key: &str) -> Option<&str> {
    key.lines().map(str::trim).rfind(|line| !line.is_empty())
}

/// The id of a key as minisign shows it: 16 characters in upper case. `None` when the key cannot be read.
#[must_use]
pub fn key_id(key: &str) -> Option<String> {
    key_line(key).and_then(raw).map(|bytes| id_of(&bytes))
}

/// The id of the key that made a signature: 16 characters in upper case. `None` when it cannot be read.
#[must_use]
pub fn signature_key_id(signature: &str) -> Option<String> {
    signature
        .lines()
        .nth(1)
        .and_then(raw)
        .map(|bytes| id_of(&bytes))
}

/// The number of the trusted comment `rules sequence N`: decimal, no sign, no leading zero, at least 1.
#[must_use]
pub fn comment_sequence(comment: &str) -> Option<u64> {
    let digits = comment.strip_prefix("rules sequence ")?;
    let plain = !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && !digits.starts_with('0');
    plain.then(|| digits.parse().ok()).flatten()
}

/// Checks 1 and 2: the signature is from a trusted key and is right for these exact bytes. Returns the
/// trusted comment and the id of the signer.
fn signed(body: &[u8], signature: &str, keys: &[String]) -> Result<(String, String), Failure> {
    let id = signature_key_id(signature).ok_or_else(signature_failure)?;
    let line = keys
        .iter()
        .filter_map(|key| key_line(key))
        .find(|line| raw(line).is_some_and(|bytes| id_of(&bytes) == id))
        .ok_or_else(|| signature_failure().with("key", &id))?;
    let key = PublicKey::from_base64(line).map_err(|_| signature_failure())?;
    let parsed = Signature::decode(signature).map_err(|_| signature_failure())?;
    key.verify(body, &parsed, false)
        .map_err(|_| signature_failure().with("key", &id))?;
    Ok((parsed.trusted_comment().to_owned(), id))
}

/// The limits of the fields; the failure names the field.
fn limits(file: &RuleFile) -> Result<(), Failure> {
    if file.sequence == 0 || i64::try_from(file.sequence).is_err() {
        return Err(invalid("sequence"));
    }
    if !file.expires.ends_with('Z') || parse_timestamp(&file.expires).is_none() {
        return Err(invalid("expires"));
    }
    if file.revoked_keys.iter().any(|id| !is_key_id(id)) {
        return Err(invalid("revoked_keys"));
    }
    if file.rules.len() > MAX_RULES {
        return Err(invalid("rules"));
    }
    let good =
        |rule: &CaptureRule| valid_site(&rule.site) && rule.types.iter().all(|t| valid_type(t));
    if file.rules.iter().all(good) {
        Ok(())
    } else {
        Err(invalid("rules"))
    }
}

fn is_key_id(text: &str) -> bool {
    text.len() == 16 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Check 3: the trusted comment and the file agree and the file keeps the limits.
fn parsed(body: &[u8], comment: &str) -> Result<RuleFile, Failure> {
    let number = comment_sequence(comment).ok_or_else(|| invalid("comment"))?;
    if body.len() > MAX_BYTES {
        return Err(invalid("size"));
    }
    let file: RuleFile = serde_json::from_slice(body).map_err(|_| invalid("json"))?;
    limits(&file)?;
    if file.sequence == number {
        Ok(file)
    } else {
        Err(invalid("sequence"))
    }
}

/// The ids that the file takes out of use, in upper case.
fn revoked_by(file: &RuleFile) -> BTreeSet<String> {
    file.revoked_keys
        .iter()
        .map(|id| id.to_ascii_uppercase())
        .collect()
}

/// Checks 1 to 4 of a file: what must hold for a file that is already stored as well as for a new one.
///
/// # Errors
/// `rules.signature`, `rules.invalid` or `rules.revoked`.
pub fn verify(
    body: &[u8],
    signature: &str,
    keys: &[String],
    revoked: &BTreeSet<String>,
) -> Result<(RuleFile, String), Failure> {
    let (comment, signer) = signed(body, signature, keys)?;
    let file = parsed(body, &comment)?;
    if revoked.contains(&signer) || revoked_by(&file).contains(&signer) {
        return Err(Failure::new("rules.revoked").with("key", &signer));
    }
    Ok((file, signer))
}

/// Checks a file against the keys, the stored state and the clock, in the fixed order: the signer is
/// trusted, the signature holds, the file is well made, the signer is not revoked, the file has not run out,
/// the file is not the stored one, the file is newer (or revokes a key that is still in use).
///
/// # Errors
/// `rules.signature`, `rules.invalid`, `rules.revoked`, `rules.expired` or `rules.old`.
pub fn check(
    body: &[u8],
    signature: &str,
    keys: &[String],
    stored: &Stored,
    now_ms: i64,
) -> Result<Checked, Failure> {
    let (file, signer) = verify(body, signature, keys, &stored.revoked)?;
    if parse_timestamp(&file.expires).is_some_and(|end| end <= now_ms) {
        return Err(Failure::new("rules.expired"));
    }
    if stored.sequence.is_some() && body == stored.body.as_slice() {
        return Ok(Checked::Current);
    }
    let revokes = !revoked_by(&file).is_subset(&stored.revoked);
    if stored
        .sequence
        .is_some_and(|sequence| file.sequence <= sequence)
        && !revokes
    {
        return Err(Failure::new("rules.old").with("sequence", file.sequence));
    }
    Ok(Checked::New { file, signer })
}

/// The ids a new file adds to the revoked set.
#[must_use]
pub fn newly_revoked(file: &RuleFile, stored: &Stored) -> Vec<String> {
    revoked_by(file)
        .difference(&stored.revoked)
        .cloned()
        .collect()
}
