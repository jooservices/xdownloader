//! Minisign: the key id names the key, Ed25519 or SLH-DSA does the proof.
use crate::{Signed, hex, unreadable};
use base64::{Engine, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use std::{fs::File, io::Read, path::Path};
use xd_core::control::Failure;

/// Checks `file` against the text of a `.minisig` file with the public keys the user has added.
///
/// A key is the text of a `.pub` file or only its second line. A key that is not readable cannot match and is skipped.
///
/// # Errors
/// `signature.unreadable` for a file or signature that cannot be read; `signature.unsupported` for a signature of an
/// old minisign that is not prehashed.
pub fn check_minisign(file: &Path, signature: &str, keys: &[String]) -> Result<Signed, Failure> {
    let id = signature
        .lines()
        .nth(1)
        .and_then(raw)
        .map(|bytes| key_id(&bytes))
        .ok_or_else(|| unreadable("signature"))?;
    let parsed = Signature::decode(signature).map_err(|_| unreadable("signature"))?;
    let Some(line) = keys.iter().find_map(|key| matching(key, &id)) else {
        return Ok(Signed::UnknownKey { key: id });
    };
    let key = PublicKey::from_base64(line).map_err(|_| unreadable("key"))?;
    let mut verifier = key
        .verify_stream(&parsed)
        .map_err(|_| Failure::new("signature.unsupported").with("key", &id))?;
    feed(file, |chunk| verifier.update(chunk))?;
    Ok(match verifier.finalize() {
        Ok(()) => Signed::Valid { key: id },
        Err(_) => Signed::Invalid { key: id },
    })
}

/// The base64 line of the key when it has this id.
fn matching<'a>(key: &'a str, id: &str) -> Option<&'a str> {
    let line = key.lines().map(str::trim).rfind(|line| !line.is_empty())?;
    (key_id(&raw(line)?) == id).then_some(line)
}

/// The bytes of a base64 line; at least the algorithm and the key id.
fn raw(line: &str) -> Option<Vec<u8>> {
    STANDARD
        .decode(line.trim())
        .ok()
        .filter(|bytes| bytes.len() >= 10)
}

/// Minisign shows the 8 bytes after the algorithm in reverse order.
fn key_id(bytes: &[u8]) -> String {
    let mut id = bytes[2..10].to_vec();
    id.reverse();
    hex(&id)
}

/// Gives the file to `sink` in pieces, so a big file never has to fit in memory.
pub(crate) fn feed(file: &Path, mut sink: impl FnMut(&[u8])) -> Result<(), Failure> {
    let mut open = File::open(file).map_err(|_| unreadable("file"))?;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        match open.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(read) => sink(&buffer[..read]),
            Err(_) => return Err(unreadable("file")),
        }
    }
}
