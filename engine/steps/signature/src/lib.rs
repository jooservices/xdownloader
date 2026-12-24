//! Checks the GPG or minisign signature that lies beside a finished file (`<file>.minisig`, `.asc`, `.sig`).
//!
//! A signature shows who published a file, not only that it is complete. A key that the user has not added is
//! reported as [`Signed::UnknownKey`], never as valid. The file is only read, never changed.
//!
//! Wired by later tickets: the keys of the user (`POST /signature-keys`, `xdl keys add`) through [`SignatureKeys`],
//! the stored result and the log of the download through [`SignatureSink`], and the setting `signature` of the
//! library through [`SignatureSettings`].
use xd_core::control::Failure;

mod gpg;
mod minisign;
mod step;

pub use gpg::check_gpg;
pub use minisign::check_minisign;
pub use step::{Signature, SignatureKeys, SignatureSettings, SignatureSink};

/// What a signature says about a file. `key` names the key: the key id of minisign, the fingerprint of OpenPGP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signed {
    /// The key of the user signed exactly this file.
    Valid {
        /// The key that signed.
        key: String,
    },
    /// The key of the user made this signature, but the file does not match it.
    Invalid {
        /// The key that signed.
        key: String,
    },
    /// The signature is from a key the user has not added; nothing is claimed about the file.
    UnknownKey {
        /// The key the signature names.
        key: String,
    },
}
impl Signed {
    /// The word the store and the API use for the field `verified`.
    pub fn verified(&self) -> &'static str {
        match self {
            Self::Valid { .. } => "matched",
            Self::Invalid { .. } => "mismatched",
            Self::UnknownKey { .. } => "unknown_key",
        }
    }
}

/// The file, the signature or a key cannot be read. `which` is `file`, `signature` or `key`.
pub(crate) fn unreadable(which: &str) -> Failure {
    Failure::new("signature.unreadable").with("what", which)
}

/// Upper case hex of bytes, the way keys are shown.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}
