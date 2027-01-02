//! Encrypted file-backed secret vault for environments without a system keyring.
//!
//! All secrets live in `secrets.bin` inside the home folder, encrypted as one JSON object with
//! XChaCha20-Poly1305 using a 32-byte key stored as 64 hexadecimal characters in a separate key
//! file outside the home folder.
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use xd_core::control::{Secret, SecretError, Secrets};
use zeroize::{Zeroize, Zeroizing};

use crate::blocking;
use crate::owner::owner_only;

/// The encrypted password file inside the home folder.
pub const DATA_FILE: &str = "secrets.bin";

const TEMP_FILE: &str = "secrets.bin.tmp";
const MAGIC: &[u8; 6] = b"XDSEC1";
const AAD: &[u8] = b"xdownloader/secrets/1";
const KEY_BYTES: usize = 32;
const NONCE_LEN: usize = 24;
const TAG_LEN: usize = 16;
const MIN_LEN: usize = MAGIC.len() + NONCE_LEN + TAG_LEN;

/// Validates a 64-character hexadecimal key (32 bytes), ignoring surrounding white space.
#[must_use]
pub fn parse_hex_key(bytes: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(bytes).ok()?.trim();
    let whole = text.len() == KEY_BYTES * 2 && text.bytes().all(|b| b.is_ascii_hexdigit());
    whole.then_some(text)
}

/// Password vault backed by an encrypted file in the home folder and a key file outside it.
#[derive(Clone)]
pub struct KeyFileVault {
    home: PathBuf,
    key_file: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl KeyFileVault {
    /// Creates a vault handle without reading or writing any file.
    #[must_use]
    pub fn new(home: &Path, key_file: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            key_file: key_file.to_path_buf(),
            lock: Arc::new(Mutex::new(())),
        }
    }

    fn read_key(&self) -> Result<Option<Zeroizing<[u8; KEY_BYTES]>>, SecretError> {
        match fs::read(&self.key_file) {
            Ok(bytes) => {
                let raw = Zeroizing::new(bytes);
                decode_key(&raw).map(Some).ok_or(SecretError::Denied)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(SecretError::Denied),
        }
    }

    fn read_data(&self) -> Result<Option<Vec<u8>>, SecretError> {
        match fs::read(self.home.join(DATA_FILE)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(SecretError::Denied),
        }
    }

    fn open_sync(&self, reference: &str) -> Result<Secret, SecretError> {
        if is_inside_home(&self.home, &self.key_file) {
            return Err(SecretError::Denied);
        }
        let key = self.read_key()?;
        let data = self.read_data()?;
        match (key, data) {
            (None, Some(_)) => Err(SecretError::Locked),
            (_, None) => Err(SecretError::Missing),
            (Some(key), Some(raw)) => {
                let mut entries = decrypt(&key, &raw)?;
                entries
                    .0
                    .remove(reference)
                    .map(Secret)
                    .ok_or(SecretError::Missing)
            }
        }
    }

    fn put_sync(&self, name: &str, secret: Secret) -> Result<String, SecretError> {
        if is_inside_home(&self.home, &self.key_file) {
            return Err(SecretError::Denied);
        }
        let key = self.read_key()?;
        let data = self.read_data()?;
        let (key, mut entries) = match (key, data) {
            (None, Some(_)) => return Err(SecretError::Locked),
            (None, None) => (create_key_file(&self.key_file, &self.home)?, Entries::new()),
            (Some(key), None) => (key, Entries::new()),
            (Some(key), Some(raw)) => {
                let entries = decrypt(&key, &raw)?;
                (key, entries)
            }
        };
        if let Some(mut old) = entries.0.insert(name.to_owned(), secret.0) {
            old.zeroize();
        }
        let sealed = encrypt(&key, &entries)?;
        write_data_file(&self.home, &sealed)?;
        Ok(name.to_owned())
    }

    fn remove_sync(&self, reference: &str) -> Result<(), SecretError> {
        if is_inside_home(&self.home, &self.key_file) {
            return Err(SecretError::Denied);
        }
        let key = self.read_key()?;
        let data = self.read_data()?;
        let (key, raw) = match (key, data) {
            (None, Some(_)) => return Err(SecretError::Locked),
            (_, None) => return Ok(()),
            (Some(key), Some(raw)) => (key, raw),
        };
        let mut entries = decrypt(&key, &raw)?;
        if let Some(mut old) = entries.0.remove(reference) {
            old.zeroize();
            let sealed = encrypt(&key, &entries)?;
            write_data_file(&self.home, &sealed)?;
        }
        Ok(())
    }
}

impl fmt::Debug for KeyFileVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyFileVault")
            .field("home", &self.home)
            .field("key_file", &self.key_file)
            .finish()
    }
}

#[async_trait]
impl Secrets for KeyFileVault {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        let vault = self.clone();
        let reference = reference.to_owned();
        blocking(move || {
            let _guard = vault.lock.lock().unwrap_or_else(PoisonError::into_inner);
            vault.open_sync(&reference)
        })
        .await
    }

    async fn put(&self, name: &str, secret: Secret) -> Result<String, SecretError> {
        let vault = self.clone();
        let name = name.to_owned();
        blocking(move || {
            let _guard = vault.lock.lock().unwrap_or_else(PoisonError::into_inner);
            vault.put_sync(&name, secret)
        })
        .await
    }

    async fn remove(&self, reference: &str) -> Result<(), SecretError> {
        let vault = self.clone();
        let reference = reference.to_owned();
        blocking(move || {
            let _guard = vault.lock.lock().unwrap_or_else(PoisonError::into_inner);
            vault.remove_sync(&reference)
        })
        .await
    }
}

struct Entries(BTreeMap<String, String>);

impl Entries {
    fn new() -> Self {
        Self(BTreeMap::new())
    }
}

impl Drop for Entries {
    fn drop(&mut self) {
        for (mut key, mut value) in std::mem::take(&mut self.0) {
            key.zeroize();
            value.zeroize();
        }
    }
}

fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn decode_key(bytes: &[u8]) -> Option<Zeroizing<[u8; KEY_BYTES]>> {
    let hex = parse_hex_key(bytes)?;
    let (pairs, _) = hex.as_bytes().as_chunks::<2>();
    let mut out = Zeroizing::new([0u8; KEY_BYTES]);
    for (slot, &[hi, lo]) in out.iter_mut().zip(pairs) {
        *slot = (hex_nibble(hi)? << 4) | hex_nibble(lo)?;
    }
    Some(out)
}

fn format_hex_lower(key: &[u8; KEY_BYTES]) -> Zeroizing<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut text = Zeroizing::new(String::with_capacity(KEY_BYTES * 2));
    for &byte in key {
        text.push(HEX[(byte >> 4) as usize] as char);
        text.push(HEX[(byte & 0x0f) as usize] as char);
    }
    text
}

fn decrypt(key: &[u8; KEY_BYTES], raw: &[u8]) -> Result<Entries, SecretError> {
    if raw.len() < MIN_LEN || &raw[..MAGIC.len()] != MAGIC {
        return Err(SecretError::Denied);
    }
    let nonce_end = MAGIC.len() + NONCE_LEN;
    let nonce: [u8; NONCE_LEN] = raw[MAGIC.len()..nonce_end]
        .try_into()
        .map_err(|_| SecretError::Denied)?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let plain = Zeroizing::new(
        cipher
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: &raw[nonce_end..],
                    aad: AAD,
                },
            )
            .map_err(|_| SecretError::Denied)?,
    );
    let map: BTreeMap<String, String> =
        serde_json::from_slice(&plain).map_err(|_| SecretError::Denied)?;
    Ok(Entries(map))
}

fn encrypt(key: &[u8; KEY_BYTES], entries: &Entries) -> Result<Vec<u8>, SecretError> {
    let plain = Zeroizing::new(serde_json::to_vec(&entries.0).map_err(|_| SecretError::Denied)?);
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|_| SecretError::Denied)?;
    let cipher = XChaCha20Poly1305::new(key.into());
    let ciphertext = cipher
        .encrypt(
            &XNonce::from(nonce),
            Payload {
                msg: &plain,
                aad: AAD,
            },
        )
        .map_err(|_| SecretError::Denied)?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + ciphertext.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

fn open_options_closed() -> OpenOptions {
    let mut open = OpenOptions::new();
    open.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(0o600);
    }
    open
}

fn write_and_flush(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).truncate(true).open(path)?;
    file.write_all(bytes)?;
    file.flush()?;
    file.sync_all()
}

fn temp_sibling(path: &Path) -> Option<PathBuf> {
    let mut name = path.file_name()?.to_os_string();
    name.push(".tmp");
    Some(path.with_file_name(name))
}

fn write_atomic_with(
    tmp: &Path,
    dest: &Path,
    bytes: &[u8],
    write_fn: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let step = open_options_closed()
        .open(tmp)
        .map(drop)
        .and_then(|()| owner_only(tmp))
        .and_then(|()| write_fn(tmp, bytes))
        .and_then(|()| fs::rename(tmp, dest));
    if step.is_err() {
        let _ = fs::remove_file(tmp);
    }
    step
}

fn create_key_file_with(
    path: &Path,
    home: &Path,
    write_fn: impl FnOnce(&Path, &[u8]) -> io::Result<()>,
) -> Result<Zeroizing<[u8; KEY_BYTES]>, SecretError> {
    let parent = match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    if !parent.is_dir() {
        return Err(SecretError::Locked);
    }
    if !home.is_dir() {
        return Err(SecretError::Denied);
    }
    let tmp = temp_sibling(path).ok_or(SecretError::Denied)?;
    let mut key = Zeroizing::new([0u8; KEY_BYTES]);
    getrandom::fill(key.as_mut()).map_err(|_| SecretError::Denied)?;
    let hex = format_hex_lower(&key);
    write_atomic_with(&tmp, path, hex.as_bytes(), write_fn).map_err(|_| SecretError::Denied)?;
    Ok(key)
}

fn create_key_file(path: &Path, home: &Path) -> Result<Zeroizing<[u8; KEY_BYTES]>, SecretError> {
    create_key_file_with(path, home, write_and_flush)
}

fn write_data_file(home: &Path, bytes: &[u8]) -> Result<(), SecretError> {
    let tmp = home.join(TEMP_FILE);
    let dest = home.join(DATA_FILE);
    write_atomic_with(&tmp, &dest, bytes, write_and_flush).map_err(|_| SecretError::Denied)
}

fn resolve_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
    };
    let mut out = PathBuf::new();
    for part in abs.components() {
        match part {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(part.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if let Ok(canon) = fs::canonicalize(&out) {
                    out = canon;
                }
                out.pop();
            }
            Component::Normal(name) => {
                out.push(name);
                if let Ok(canon) = fs::canonicalize(&out) {
                    out = canon;
                }
            }
        }
    }
    out
}

#[cfg(unix)]
fn same_component(a: Component<'_>, b: Component<'_>) -> bool {
    a == b
}

#[cfg(windows)]
fn same_component(a: Component<'_>, b: Component<'_>) -> bool {
    a.as_os_str()
        .to_string_lossy()
        .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
}

fn is_inside_home(home: &Path, key_file: &Path) -> bool {
    let base = resolve_path(home);
    let child = resolve_path(key_file);
    let mut base_parts = base.components().peekable();
    if base_parts.peek().is_none() {
        return false;
    }
    let mut child_parts = child.components();
    for base_part in base_parts {
        let Some(child_part) = child_parts.next() else {
            return false;
        };
        if !same_component(child_part, base_part) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_atomic_key_creation_write_failure_leaves_no_key_and_retry_completes_ac3() {
        let home = tempfile::tempdir().expect("home");
        let keys = tempfile::tempdir().expect("keys");
        let key_path = keys.path().join("secrets.key");
        let tmp_path = temp_sibling(&key_path).expect("temp sibling");

        let failed = create_key_file_with(&key_path, home.path(), |tmp, _| {
            assert_eq!(tmp, tmp_path);
            assert!(tmp.is_file());
            assert!(!key_path.exists());
            fs::write(tmp, b"partial")?;
            Err(io::Error::other("simulated write failure"))
        });
        assert_eq!(failed.unwrap_err(), SecretError::Denied);
        assert!(
            !key_path.exists(),
            "failed creation must not leave an empty or partial key file"
        );
        assert!(
            !tmp_path.exists(),
            "failed creation must clean up its temp file"
        );

        let key = create_key_file(&key_path, home.path()).expect("retry succeeds");
        let text = fs::read_to_string(&key_path).expect("key readable");
        assert_eq!(text.len(), KEY_BYTES * 2);
        assert_eq!(text, *format_hex_lower(&key));
        assert!(!tmp_path.exists());
    }

    #[tokio::test]
    async fn test_atomic_key_creation_recovers_after_crash_leaving_empty_temp_file_ac3() {
        let home = tempfile::tempdir().expect("home");
        let keys = tempfile::tempdir().expect("keys");
        let key_path = keys.path().join("secrets.key");
        let tmp_path = temp_sibling(&key_path).expect("temp sibling");

        // Simulate a hard crash after creating the temp file and before rename.
        fs::write(&tmp_path, b"").expect("empty temp left by crash");
        assert!(!key_path.exists());

        let vault = KeyFileVault::new(home.path(), &key_path);
        vault
            .put("site/ftp.example.test", Secret("pw-after-crash".into()))
            .await
            .expect("vault recovers cleanly");

        let text = fs::read_to_string(&key_path).expect("complete key file");
        assert_eq!(parse_hex_key(text.as_bytes()), Some(text.as_str()));
        assert!(!tmp_path.exists());
        assert_eq!(
            vault.open("site/ftp.example.test").await.expect("open").0,
            "pw-after-crash"
        );
    }

    #[test]
    fn test_temp_sibling_rejects_path_without_file_name() {
        assert!(temp_sibling(Path::new("/")).is_none());
    }
}
