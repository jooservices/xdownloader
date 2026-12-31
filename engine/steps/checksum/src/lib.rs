//! Checksum of finished files: verifies SHA-256, SHA-1, MD5, and CRC32 digests in 1 MiB blocks
//! and finds checksums published beside a download.

pub mod published;

use std::io::Read;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use md5::Md5;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use xd_core::control::{Failure, Stop};
use xd_core::step::{Step, StepContext, StepError};

/// Size of each read block when hashing a file: 1 MiB.
const BLOCK_SIZE: usize = 1024 * 1024;

/// JSON Schema for [`ChecksumOptions`].
const SCHEMA: &str = r#"{
  "type": "object",
  "properties": {
    "algorithm": {
      "type": "string",
      "enum": ["sha256", "sha1", "md5", "crc32"]
    },
    "expected": {
      "type": "string",
      "description": "Expected hexadecimal digest; empty or omitted skips verification"
    }
  },
  "additionalProperties": false
}"#;

/// Checksum algorithm.
///
/// MD5, SHA-1, and CRC32 only compare for accidental corruption; they do not protect against
/// deliberate tampering.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Algorithm {
    /// SHA-256 (64 hex characters).
    Sha256,
    /// SHA-1 (40 hex characters; comparison only).
    Sha1,
    /// MD5 (32 hex characters; comparison only).
    Md5,
    /// IEEE CRC32 (8 hex characters; comparison only).
    Crc32,
}

/// Options for the [`Checksum`] step.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChecksumOptions {
    /// Digest algorithm to compute.
    pub algorithm: Algorithm,
    /// Expected hexadecimal digest (compared case-insensitively).
    pub expected: String,
}

/// Verifies finished files against an expected checksum without modifying or deleting them.
///
/// Without an expected value the step does nothing and returns the files unchanged. A mismatch
/// fails with `checksum.mismatch` carrying both `expected` and `actual`.
pub struct Checksum;

#[async_trait]
impl Step for Checksum {
    fn id(&self) -> &str {
        "checksum"
    }

    fn options_schema(&self) -> &'static str {
        SCHEMA
    }

    async fn run(
        &self,
        files: Vec<PathBuf>,
        options: &Value,
        cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        let Some(opts) = parse_options(options)? else {
            return Ok(files);
        };
        let expected = opts.expected.trim().to_ascii_lowercase();
        for file in &files {
            let path = file.clone();
            let stop = cx.stop.clone();
            let algorithm = opts.algorithm;
            let actual = tokio::task::spawn_blocking(move || hash_file(&path, algorithm, &stop))
                .await
                .expect("checksum hashing task did not panic")?;
            if actual != expected {
                return Err(mismatch(&expected, &actual));
            }
        }
        Ok(files)
    }
}

/// `Ok(None)` when no expected value was given (so the step does nothing).
fn parse_options(options: &Value) -> Result<Option<ChecksumOptions>, StepError> {
    if is_absent(options) {
        return Ok(None);
    }
    serde_json::from_value::<ChecksumOptions>(options.clone())
        .map(Some)
        .map_err(|_| invalid_options())
}

fn is_absent(options: &Value) -> bool {
    match options {
        Value::Null => true,
        Value::Object(map) => match map.get("expected") {
            None | Some(Value::Null) => true,
            Some(Value::String(text)) => text.trim().is_empty(),
            Some(_) => false,
        },
        _ => false,
    }
}

fn hash_file(path: &Path, algorithm: Algorithm, stop: &Stop) -> Result<String, StepError> {
    check_stop(stop)?;
    let mut file = std::fs::File::open(path).map_err(io_error)?;
    let mut hasher = Hasher::new(algorithm);
    let mut buffer = vec![0_u8; BLOCK_SIZE];
    loop {
        check_stop(stop)?;
        let read = file.read(&mut buffer).map_err(io_error)?;
        if read == 0 {
            return Ok(hasher.finish());
        }
        hasher.update(&buffer[..read]);
    }
}

fn check_stop(stop: &Stop) -> Result<(), StepError> {
    if *stop.0.borrow() {
        Err(StepError {
            failure: Failure::new("task.stopped"),
            retryable: true,
        })
    } else {
        Ok(())
    }
}

enum Hasher {
    Sha256(Sha256),
    Sha1(Sha1),
    Md5(Md5),
    Crc32(crc32fast::Hasher),
}

impl Hasher {
    fn new(algorithm: Algorithm) -> Self {
        match algorithm {
            Algorithm::Sha256 => Self::Sha256(Sha256::new()),
            Algorithm::Sha1 => Self::Sha1(Sha1::new()),
            Algorithm::Md5 => Self::Md5(Md5::new()),
            Algorithm::Crc32 => Self::Crc32(crc32fast::Hasher::new()),
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha256(h) => h.update(bytes),
            Self::Sha1(h) => h.update(bytes),
            Self::Md5(h) => h.update(bytes),
            Self::Crc32(h) => h.update(bytes),
        }
    }

    fn finish(self) -> String {
        match self {
            Self::Sha256(h) => hex(&h.finalize()),
            Self::Sha1(h) => hex(&h.finalize()),
            Self::Md5(h) => hex(&h.finalize()),
            Self::Crc32(h) => format!("{:08x}", h.finalize()),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

fn io_error(error: std::io::Error) -> StepError {
    match error.kind() {
        std::io::ErrorKind::NotFound => StepError {
            failure: Failure::new("file.missing"),
            retryable: false,
        },
        _ => StepError {
            failure: Failure::new("disk.failed"),
            retryable: false,
        },
    }
}

fn invalid_options() -> StepError {
    StepError {
        failure: Failure::new("setting.invalid").with("field", "checksum"),
        retryable: false,
    }
}

fn mismatch(expected: &str, actual: &str) -> StepError {
    StepError {
        failure: Failure::new("checksum.mismatch")
            .with("expected", expected)
            .with("actual", actual),
        retryable: false,
    }
}
