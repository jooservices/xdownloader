//! Integration tests for the `checksum` step (XDWL-306).

use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::watch;
use xd_core::control::{
    Desired, Plan, Secret, SecretError, Secrets, Snapshot, State, Stop, Target,
};
use xd_core::lane::{Lane, Lanes};
use xd_core::source::Request;
use xd_core::step::{Step, StepContext};
use xd_step_checksum::{Algorithm, Checksum, ChecksumOptions};

const CONTENT: &[u8] = b"hello world";
const SHA256_HELLO: &str = "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";
const SHA1_HELLO: &str = "2aae6c35c94fcfb415dbe95f408b9ce91ee846ed";
const MD5_HELLO: &str = "5eb63bbbe01eeed093cb22bb8f5acdc3";
const CRC32_HELLO: &str = "0d4a1185";

struct Dummy;

#[async_trait]
impl Secrets for Dummy {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Locked)
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        Err(SecretError::Locked)
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Err(SecretError::Locked)
    }
}

#[async_trait]
impl Lanes for Dummy {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        vec![]
    }
    async fn changed(&self) {}
}

fn snapshot() -> Snapshot {
    Snapshot {
        id: "dl_01".into(),
        name: "file.bin".into(),
        target: Target::default(),
        request: Request::default(),
        desired: Desired::Running,
        state: State::Completed,
        hold: None,
        paused_by: None,
        done: CONTENT.len() as u64,
        size: Some(CONTENT.len() as u64),
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: 0,
        revision: 1,
    }
}

async fn run_step(
    files: Vec<PathBuf>,
    options: &Value,
    stopped: bool,
) -> Result<Vec<PathBuf>, xd_core::step::StepError> {
    let dl = snapshot();
    let dummy = Dummy;
    let (_tx, rx) = watch::channel(stopped);
    let cx = StepContext {
        download: &dl,
        secrets: &dummy,
        lanes: &dummy,
        stop: Stop(rx),
    };
    Checksum.run(files, options, cx).await
}

#[tokio::test]
async fn test_wrong_checksum_keeps_file_and_reports_both_values_ac1() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.bin");
    std::fs::write(&path, CONTENT).unwrap();

    let wrong = format!("{}0", &SHA256_HELLO[..SHA256_HELLO.len() - 1]);
    let options = serde_json::to_value(ChecksumOptions {
        algorithm: Algorithm::Sha256,
        expected: wrong.clone(),
    })
    .unwrap();

    let err = run_step(vec![path.clone()], &options, false)
        .await
        .expect_err("wrong checksum must fail");

    assert!(!err.retryable);
    assert_eq!(err.failure.code, "checksum.mismatch");
    assert_eq!(err.failure.values.get("expected"), Some(&wrong));
    assert_eq!(
        err.failure.values.get("actual").map(String::as_str),
        Some(SHA256_HELLO)
    );
    assert!(path.exists(), "file must be kept after checksum mismatch");
    assert_eq!(std::fs::read(&path).unwrap(), CONTENT);
}

#[tokio::test]
async fn test_right_sha256_succeeds_ac2() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive.bin");
    std::fs::write(&path, CONTENT).unwrap();

    let options = serde_json::to_value(ChecksumOptions {
        algorithm: Algorithm::Sha256,
        expected: SHA256_HELLO.into(),
    })
    .unwrap();

    let out = run_step(vec![path.clone()], &options, false)
        .await
        .expect("matching SHA-256 must pass");

    assert_eq!(out, vec![path]);
}

#[tokio::test]
async fn test_comparison_ignores_case_and_surrounding_whitespace() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("upper.bin");
    std::fs::write(&path, CONTENT).unwrap();

    let options = serde_json::to_value(ChecksumOptions {
        algorithm: Algorithm::Sha256,
        expected: format!("  {}  ", SHA256_HELLO.to_uppercase()),
    })
    .unwrap();

    let out = run_step(vec![path.clone()], &options, false)
        .await
        .expect("uppercase checksum must match");
    assert_eq!(out, vec![path]);
}

#[tokio::test]
async fn test_all_four_algorithms_match_known_vectors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hello.txt");
    std::fs::write(&path, CONTENT).unwrap();

    let vectors = [
        (Algorithm::Sha256, SHA256_HELLO),
        (Algorithm::Sha1, SHA1_HELLO),
        (Algorithm::Md5, MD5_HELLO),
        (Algorithm::Crc32, CRC32_HELLO),
    ];

    for (algorithm, expected) in vectors {
        let options = serde_json::to_value(ChecksumOptions {
            algorithm,
            expected: expected.into(),
        })
        .unwrap();
        let out = run_step(vec![path.clone()], &options, false)
            .await
            .expect("known vector must match");
        assert_eq!(out, vec![path.clone()]);
    }
}

#[tokio::test]
async fn test_large_file_spans_multiple_one_mib_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("multi-mib.bin");
    // 2.5 MiB of zero bytes: forces at least 3 block reads of 1 MiB.
    let bytes = vec![0_u8; 2 * 1024 * 1024 + 512 * 1024];
    std::fs::write(&path, &bytes).unwrap();

    // SHA-256 of 2,621,440 zero bytes (verified with `head -c 2621440 /dev/zero | sha256sum`).
    let expected = "6de7493c5c90f643357c268fbaaf461c1567e0334e4948023ce17268403aa37a";
    let options = serde_json::to_value(ChecksumOptions {
        algorithm: Algorithm::Sha256,
        expected: expected.into(),
    })
    .unwrap();

    let out = run_step(vec![path.clone()], &options, false)
        .await
        .expect("2.5 MiB file hash must match");
    assert_eq!(out, vec![path]);
}

#[tokio::test]
async fn test_without_expected_value_step_does_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("not-even-read.bin");

    for options in [
        Value::Null,
        json!({}),
        json!({ "algorithm": "sha256", "expected": "" }),
        json!({ "algorithm": "sha256", "expected": "   " }),
        json!({ "algorithm": "sha256", "expected": null }),
    ] {
        let out = run_step(vec![missing.clone()], &options, false)
            .await
            .expect("empty expected value skips hashing");
        assert_eq!(out, vec![missing.clone()]);
    }
}

#[tokio::test]
async fn test_empty_file_list_succeeds() {
    let options = serde_json::to_value(ChecksumOptions {
        algorithm: Algorithm::Sha256,
        expected: SHA256_HELLO.into(),
    })
    .unwrap();
    let out = run_step(Vec::new(), &options, false).await.unwrap();
    assert!(out.is_empty());
}

#[tokio::test]
async fn test_invalid_options_missing_file_directory_and_stop_return_coded_errors() {
    let dir = tempfile::tempdir().unwrap();
    let present = dir.path().join("ok.bin");
    std::fs::write(&present, CONTENT).unwrap();

    for bad_options in [
        json!({ "algorithm": "blake99", "expected": "abcd" }),
        json!({ "algorithm": "sha256", "expected": 123 }),
        json!(42),
    ] {
        let err = run_step(vec![present.clone()], &bad_options, false)
            .await
            .unwrap_err();
        assert_eq!(err.failure.code, "setting.invalid");
        assert!(!err.retryable);
    }

    let valid = serde_json::to_value(ChecksumOptions {
        algorithm: Algorithm::Sha256,
        expected: SHA256_HELLO.into(),
    })
    .unwrap();

    let missing = dir.path().join("gone.bin");
    let err = run_step(vec![missing], &valid, false).await.unwrap_err();
    assert_eq!(err.failure.code, "file.missing");
    assert!(!err.retryable);

    let err = run_step(vec![dir.path().to_path_buf()], &valid, false)
        .await
        .unwrap_err();
    assert_eq!(err.failure.code, "disk.failed");
    assert!(!err.retryable);

    let err = run_step(vec![present], &valid, true).await.unwrap_err();
    assert_eq!(err.failure.code, "task.stopped");
    assert!(err.retryable);
}

#[test]
fn test_id_and_options_schema_are_valid() {
    assert_eq!(Checksum.id(), "checksum");
    let schema: Value = serde_json::from_str(Checksum.options_schema()).expect("valid JSON schema");
    assert_eq!(schema["type"], "object");
    assert_eq!(
        schema["properties"]["algorithm"]["enum"],
        json!(["sha256", "sha1", "md5", "crc32"])
    );
    assert_eq!(schema["properties"]["expected"]["type"], "string");
}
