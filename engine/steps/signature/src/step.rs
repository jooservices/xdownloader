//! The step: finds the signature beside each file, checks it with the keys of the user, tells the store and the log.
use crate::{Signed, check_gpg, check_minisign, unreadable};
use async_trait::async_trait;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
use xd_core::{
    control::Failure,
    step::{Step, StepContext, StepError},
};

/// The setting `signature` of the module library; the start value is `true`.
#[async_trait]
pub trait SignatureSettings: Send + Sync {
    /// The value now, read at every run so a change counts at once.
    async fn enabled(&self) -> bool;
}

/// The public keys the user has added with `POST /signature-keys` or `xdl keys add`.
#[async_trait]
pub trait SignatureKeys: Send + Sync {
    /// Keys of minisign: the text of a `.pub` file or its second line.
    async fn minisign(&self) -> Vec<String>;
    /// Keys of OpenPGP, armored or binary.
    async fn openpgp(&self) -> Vec<Vec<u8>>;
}

/// Where the result goes; the store of the download and the log give it when they are wired.
#[async_trait]
pub trait SignatureSink: Send + Sync {
    /// Keeps the result with the download; `Signed::verified` is the word of the field `verified`.
    async fn record(&self, download: &str, state: &Signed);
    /// Writes a code to the log of the download.
    async fn log(&self, download: &str, code: &str);
}

/// Checks the files of a finished download. It never changes or deletes them. A file without a signature beside it
/// is left alone; a file that does not match its signature fails the step with `signature.invalid` and the key.
pub struct Signature {
    settings: Arc<dyn SignatureSettings>,
    keys: Arc<dyn SignatureKeys>,
    sink: Arc<dyn SignatureSink>,
}
impl Signature {
    /// Wires the three sources.
    pub fn new(
        settings: Arc<dyn SignatureSettings>,
        keys: Arc<dyn SignatureKeys>,
        sink: Arc<dyn SignatureSink>,
    ) -> Self {
        Self {
            settings,
            keys,
            sink,
        }
    }

    /// The worst result of all files: invalid, else unknown key, else valid. `None`: no file has a signature.
    async fn look(&self, files: &[PathBuf]) -> Result<Option<Signed>, Failure> {
        let minisign = Arc::new(self.keys.minisign().await);
        let openpgp = Arc::new(self.keys.openpgp().await);
        let mut worst: Option<Signed> = None;
        for file in files {
            let (file, minisign, openpgp) = (file.clone(), minisign.clone(), openpgp.clone());
            let state = tokio::task::spawn_blocking(move || examine(&file, &minisign, &openpgp))
                .await
                .unwrap_or(Err(unreadable("file")))?;
            worst = match (worst, state) {
                (_, Some(invalid @ Signed::Invalid { .. })) => return Ok(Some(invalid)),
                (Some(unknown @ Signed::UnknownKey { .. }), _) => Some(unknown),
                (_, state) => state,
            };
        }
        Ok(worst)
    }
}

#[async_trait]
impl Step for Signature {
    fn id(&self) -> &str {
        "signature"
    }

    async fn run(
        &self,
        files: Vec<PathBuf>,
        _options: &serde_json::Value,
        cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        if !self.settings.enabled().await {
            return Ok(files);
        }
        let id = &cx.download.id;
        let state = match self.look(&files).await {
            Ok(Some(state)) => state,
            Ok(None) => return Ok(files),
            Err(failure) => {
                self.sink.log(id, &failure.code).await;
                return Err(StepError {
                    failure,
                    retryable: false,
                });
            }
        };
        self.sink.record(id, &state).await;
        match state {
            Signed::Invalid { key } => Err(StepError {
                failure: Failure::new("signature.invalid").with("key", key),
                retryable: false,
            }),
            Signed::UnknownKey { .. } => {
                self.sink.log(id, "signature.unknown_key").await;
                Ok(files)
            }
            Signed::Valid { .. } => Ok(files),
        }
    }
}

/// Reads the signature beside `file` and checks it; `None` when there is none.
fn examine(
    file: &Path,
    minisign: &[String],
    openpgp: &[Vec<u8>],
) -> Result<Option<Signed>, Failure> {
    if let Some(text) = beside(file, "minisig") {
        let text = String::from_utf8_lossy(&text);
        return check_minisign(file, &text, minisign).map(Some);
    }
    match beside(file, "asc").or_else(|| beside(file, "sig")) {
        Some(bytes) => check_gpg(file, &bytes, openpgp).map(Some),
        None => Ok(None),
    }
}

/// The content of `<file>.<extension>`, when that file exists.
fn beside(file: &Path, extension: &str) -> Option<Vec<u8>> {
    let mut name = file.as_os_str().to_owned();
    name.push(".");
    name.push(extension);
    std::fs::read(PathBuf::from(name)).ok()
}
