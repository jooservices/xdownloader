//! OpenPGP: the issuer of the signature names the key; the crate pgp does the proof.
use crate::{Signed, hex, unreadable};
use pgp::{
    composed::{Deserializable, DetachedSignature, SignedPublicKey},
    packet::Signature,
    types::{KeyDetails, VerifyingKey},
};
use std::{
    cell::Cell,
    fs::File,
    io::{self, Read},
    path::Path,
};
use xd_core::control::Failure;

/// Checks `file` against a detached signature (`.asc` or `.sig`, armored or binary) with the public keys the user
/// has added. A key that is not readable cannot match and is skipped. The key is named by its fingerprint.
///
/// # Errors
/// `signature.unreadable` for a file or signature that cannot be read.
pub fn check_gpg(file: &Path, signature: &[u8], keys: &[Vec<u8>]) -> Result<Signed, Failure> {
    let detached = parse::<DetachedSignature>(signature).ok_or_else(|| unreadable("signature"))?;
    let sig = &detached.signature;
    let found = keys
        .iter()
        .filter_map(|key| parse::<SignedPublicKey>(key))
        .find_map(|key| {
            let proof = attempt(sig, &key, file).or_else(|| {
                key.public_subkeys
                    .iter()
                    .find_map(|sub| attempt(sig, sub, file))
            });
            proof.map(|proof| (hex(key.fingerprint().as_ref()), proof))
        });
    match found {
        Some((key, Ok(true))) => Ok(Signed::Valid { key }),
        Some((key, Ok(false))) => Ok(Signed::Invalid { key }),
        Some((_, Err(failure))) => Err(failure),
        None => Ok(Signed::UnknownKey { key: issuer(sig) }),
    }
}

/// Armored text or binary packets.
fn parse<T: Deserializable>(data: &[u8]) -> Option<T> {
    if data.trim_ascii_start().starts_with(b"-----BEGIN") {
        T::from_armor_single(data).ok().map(|(item, _)| item)
    } else {
        T::from_bytes(data).ok()
    }
}

/// `None`: this key did not make the signature. `Some(Ok(true))`: the file matches.
fn attempt<K: KeyDetails + VerifyingKey>(
    sig: &Signature,
    key: &K,
    file: &Path,
) -> Option<Result<bool, Failure>> {
    let fingerprint = key.fingerprint();
    let named = sig.issuer_fingerprint().contains(&&fingerprint)
        || sig.issuer_key_id().contains(&&key.legacy_key_id());
    named.then(|| {
        let failed = Cell::new(false);
        let source = Watched {
            file: File::open(file).map_err(|_| unreadable("file"))?,
            failed: &failed,
        };
        let proved = sig.verify(key, source).is_ok();
        if failed.get() {
            return Err(unreadable("file"));
        }
        Ok(proved)
    })
}

/// Who the signature says it is from: the fingerprint, else the key id.
fn issuer(sig: &Signature) -> String {
    let fingerprints = sig.issuer_fingerprint();
    let ids = sig.issuer_key_id();
    fingerprints
        .first()
        .map(|fingerprint| hex(fingerprint.as_ref()))
        .or_else(|| ids.first().map(|id| hex(id.as_ref())))
        .unwrap_or_default()
}

/// Tells a broken disk from a wrong signature, because the crate reports both as a failed proof.
struct Watched<'a> {
    file: File,
    failed: &'a Cell<bool>,
}
impl Read for Watched<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.file
            .read(buffer)
            .inspect_err(|_| self.failed.set(true))
    }
}
