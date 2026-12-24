//! What every test of the step needs: a folder, a step, a vault of passwords, a log.
use async_trait::async_trait;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::watch;
use xd_core::control::{Failure, Secret, SecretError, Secrets, Snapshot, State, Stop};
use xd_core::lane::{Lane, Lanes};
use xd_core::step::{Step, StepContext, StepError};
use xd_step_extract::{DownloadLog, Extract, Tools};

pub const FAKE: &str = env!("CARGO_BIN_EXE_xd-fake-unrar");
pub const DOWNLOAD: &str = "dl_00000000000000000000000001";

/// unrar of the user: it is found only after the user has agreed to it.
pub struct Programs {
    agreed: AtomicBool,
    path: PathBuf,
}
impl Programs {
    pub fn new(agreed: bool, path: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            agreed: AtomicBool::new(agreed),
            path: path.into(),
        })
    }
}
#[async_trait]
impl Tools for Programs {
    async fn program(&self, name: &str, _stop: Stop) -> Result<Option<PathBuf>, StepError> {
        assert_eq!(name, "unrar");
        Ok(self
            .agreed
            .load(Ordering::SeqCst)
            .then(|| self.path.clone()))
    }
}

/// A program that is agreed to but cannot be loaded.
pub struct Unloadable;
#[async_trait]
impl Tools for Unloadable {
    async fn program(&self, _name: &str, _stop: Stop) -> Result<Option<PathBuf>, StepError> {
        Err(StepError {
            failure: Failure::new("tool.checksum"),
            retryable: false,
        })
    }
}

/// The log of the download.
#[derive(Default)]
pub struct Journal(Mutex<Vec<(String, Failure)>>);
impl Journal {
    pub fn entries(&self, code: &str) -> Vec<Failure> {
        let all = self.0.lock().unwrap();
        all.iter()
            .filter(|(_, entry)| entry.code == code)
            .map(|(_, entry)| entry.clone())
            .collect()
    }
    pub fn all(&self) -> Vec<(String, Failure)> {
        self.0.lock().unwrap().clone()
    }
}
#[async_trait]
impl DownloadLog for Journal {
    async fn write(&self, download: &str, entry: Failure) {
        self.0.lock().unwrap().push((download.to_owned(), entry));
    }
}

/// Saved passwords by reference; a reference can be made to fail.
pub struct Vault {
    pub secrets: BTreeMap<String, String>,
    pub fails: Option<SecretError>,
    pub opened: Mutex<Vec<String>>,
}
impl Vault {
    pub fn new(pairs: &[(&str, &str)]) -> Self {
        Self {
            secrets: pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
            fails: None,
            opened: Mutex::default(),
        }
    }
}
#[async_trait]
impl Secrets for Vault {
    async fn open(&self, reference: &str) -> Result<Secret, SecretError> {
        self.opened.lock().unwrap().push(reference.to_owned());
        if let Some(error) = self.fails {
            return Err(error);
        }
        self.secrets
            .get(reference)
            .map(|value| Secret(value.clone()))
            .ok_or(SecretError::Missing)
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        unreachable!("extract stores no secret")
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        unreachable!("extract removes no secret")
    }
}

pub struct Roads;
#[async_trait]
impl Lanes for Roads {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        unreachable!("extract opens no connection")
    }
    async fn changed(&self) {
        unreachable!("extract opens no connection")
    }
}

pub fn snapshot() -> Snapshot {
    Snapshot {
        id: DOWNLOAD.into(),
        name: "files".into(),
        state: State::Completed,
        desired: Default::default(),
        request: Default::default(),
        target: Default::default(),
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Default::default(),
        revision: 1,
        added_at: 0,
        size: None,
        done: 0,
        failure: None,
        hold: None,
        paused_by: None,
    }
}

/// A folder with the archives, a step and what it needs.
pub struct Rig {
    pub dir: tempfile::TempDir,
    pub journal: Arc<Journal>,
    pub vault: Vault,
    pub quiet: watch::Sender<bool>,
    pub stop: Stop,
    pub agreed: bool,
}
impl Rig {
    pub fn new() -> Self {
        let (quiet, rx) = watch::channel(false);
        Self {
            dir: tempfile::tempdir().unwrap(),
            journal: Arc::default(),
            vault: Vault::new(&[]),
            quiet,
            stop: Stop(rx),
            agreed: true,
        }
    }
    pub fn step(&self) -> Extract {
        Extract::new(Programs::new(self.agreed, FAKE), self.journal.clone())
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    pub fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }
    pub async fn run(
        &self,
        step: &Extract,
        files: &[PathBuf],
        options: Value,
    ) -> Result<Vec<PathBuf>, StepError> {
        let download = snapshot();
        let cx = StepContext {
            download: &download,
            secrets: &self.vault,
            lanes: &Roads,
            stop: self.stop.clone(),
        };
        step.run(files.to_vec(), &options, cx).await
    }
    /// The arguments of every call of the fake, oldest first.
    pub fn calls(&self) -> Vec<String> {
        let text = fs::read_to_string(self.path("xd-fake-unrar.calls")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }
}

pub fn failure(error: &StepError) -> (&str, bool) {
    (error.failure.code.as_str(), error.retryable)
}

pub fn sha256(path: &Path) -> String {
    let digest = Sha256::digest(fs::read(path).unwrap());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn sha256_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Every file below `root` as a relative path with `/`, sorted.
pub fn tree(root: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(read) = fs::read_dir(dir) else { return };
        for entry in read.flatten() {
            let path = entry.path();
            let name = path
                .strip_prefix(base)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            out.push(name);
            if path.is_dir() {
                walk(base, &path, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, root, &mut out);
    out.sort();
    out
}

/// A ZIP, with AES encryption when there is a password. A name is written as it is given.
pub fn zip_bytes(entries: &[(&str, &[u8])], password: Option<&str>) -> Vec<u8> {
    use std::io::Write;
    use zip::write::SimpleFileOptions;
    use zip::{AesMode, ZipWriter};
    let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let mut options = SimpleFileOptions::default();
    if let Some(password) = password {
        options = options.with_aes_encryption(AesMode::Aes256, password);
    }
    for (name, data) in entries {
        if name.ends_with('/') {
            writer.add_directory(*name, options).unwrap();
        } else {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

/// A 7z; the names and the data are encrypted when there is a password.
pub fn sevenz_bytes(entries: &[(&str, &[u8])], password: Option<&str>) -> Vec<u8> {
    use sevenz_rust2::encoder_options::AesEncoderOptions;
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod, Password};
    let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
    if let Some(password) = password {
        writer.set_content_methods(vec![
            AesEncoderOptions::new(Password::new(password)).into(),
            EncoderMethod::LZMA2.into(),
        ]);
    }
    for (name, data) in entries {
        if name.ends_with('/') {
            let entry = ArchiveEntry::new_directory(name.trim_end_matches('/'));
            writer.push_archive_entry::<&[u8]>(entry, None).unwrap();
        } else {
            let entry = ArchiveEntry::new_file(name);
            writer.push_archive_entry(entry, Some(*data)).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

/// Cuts bytes into `count` parts of nearly the same size, as a splitting program does.
pub fn split(bytes: &[u8], count: usize) -> Vec<Vec<u8>> {
    let size = bytes.len().div_ceil(count);
    bytes.chunks(size).map(<[u8]>::to_vec).collect()
}

/// Some text of `len` bytes that does not repeat, so it does not pack well.
pub fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect()
}

/// A 7z that is not packed, so a changed byte in it is found by the checksum.
pub fn sevenz_stored(entries: &[(&str, &[u8])]) -> Vec<u8> {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter, EncoderMethod};
    let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
    writer.set_content_methods(vec![EncoderMethod::COPY.into()]);
    for (name, data) in entries {
        let entry = ArchiveEntry::new_file(name);
        writer.push_archive_entry(entry, Some(*data)).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// A 7z with one file `name` that has these Windows attributes (the high half is a Unix mode).
pub fn sevenz_with_attributes(name: &str, attributes: u32) -> Vec<u8> {
    use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
    let mut writer = ArchiveWriter::new(std::io::Cursor::new(Vec::new())).unwrap();
    let mut entry = ArchiveEntry::new_file(name);
    entry.has_windows_attributes = true;
    entry.windows_attributes = attributes;
    writer
        .push_archive_entry(entry, Some(&b"target"[..]))
        .unwrap();
    let mut plain = ArchiveEntry::new_file("plain.txt");
    plain.has_windows_attributes = true;
    plain.windows_attributes = 0x20;
    writer
        .push_archive_entry(plain, Some(&b"plain"[..]))
        .unwrap();
    writer.finish().unwrap().into_inner()
}
