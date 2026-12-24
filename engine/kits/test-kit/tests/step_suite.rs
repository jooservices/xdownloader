use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use xd_core::control::{Failure, Secret, Secrets};
use xd_core::lane::Lanes;
use xd_core::step::{Step, StepContext, StepError};
use xd_test_kit::{Fixture, step_suite};

#[derive(Clone, Copy)]
enum Mode {
    Copy,
    EmptyResult,
    Edits,
    Stuck,
    OtherCode,
    NeverFails,
    AlwaysFails,
}

struct Probe(Mode);

fn error(code: &str) -> StepError {
    StepError {
        failure: Failure::new(code),
        retryable: false,
    }
}

/// Uses what the suite gives a step, so the suite shows that it works.
async fn poke(cx: &StepContext<'_>) {
    poke_secrets(cx.secrets).await;
    poke_lanes(cx.lanes).await;
    assert_eq!(cx.download.revision, 1);
}

async fn poke_secrets(secrets: &dyn Secrets) {
    assert!(secrets.open("ref").await.is_err());
    assert!(secrets.put("name", Secret("value".into())).await.is_err());
    assert!(secrets.remove("ref").await.is_err());
}

async fn poke_lanes(lanes: &dyn Lanes) {
    assert!(lanes.allowed().is_empty());
    let waited = tokio::time::timeout(Duration::from_secs(1), lanes.changed()).await;
    assert!(waited.is_err());
}

#[async_trait]
impl Step for Probe {
    fn id(&self) -> &str {
        "probe"
    }

    async fn run(
        &self,
        files: Vec<PathBuf>,
        options: &Value,
        cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        if options["poke"] == json!(true) {
            poke(&cx).await;
        }
        let fail = options["fail"] == json!(true);
        match self.0 {
            Mode::Copy | Mode::Stuck if fail => Err(error("probe.bad")),
            Mode::OtherCode if fail => Err(error("probe.other")),
            Mode::Copy | Mode::NeverFails | Mode::OtherCode => Ok(files),
            Mode::EmptyResult => Ok(Vec::new()),
            Mode::Edits => {
                fs::write(&files[0], b"changed").expect("write");
                Ok(files)
            }
            Mode::Stuck => {
                tokio::time::sleep(Duration::from_secs(3600)).await;
                Ok(files)
            }
            Mode::AlwaysFails => Err(error("probe.bad")),
        }
    }
}

fn fixtures(dir: &Path) -> (Fixture, Fixture) {
    let file = dir.join("a.bin");
    fs::write(&file, b"data").expect("write");
    let good = Fixture {
        files: vec![file.clone()],
        options: json!({ "poke": true }),
        expect: Ok(vec![file.clone()]),
    };
    let bad = Fixture {
        files: vec![file, dir.join("missing.bin")],
        options: json!({ "fail": true }),
        expect: Err("probe.bad"),
    };
    (good, bad)
}

async fn run(mode: Mode) {
    let dir = tempfile::tempdir().expect("folder");
    let (good, bad) = fixtures(dir.path());
    step_suite(Arc::new(Probe(mode)), good, bad).await;
}

#[tokio::test(start_paused = true)]
async fn test_correct_step_passes_ac3() {
    run(Mode::Copy).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "stop_within_5_s")]
async fn test_step_that_ignores_stop_fails_ac1() {
    run(Mode::Stuck).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "result: got []")]
async fn test_wrong_files_fail() {
    run(Mode::EmptyResult).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "input_untouched")]
async fn test_step_that_changes_its_input_fails() {
    run(Mode::Edits).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "coded_failure: the step failed with another code")]
async fn test_other_code_fails() {
    run(Mode::OtherCode).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "coded_failure: the step worked, wanted probe.bad")]
async fn test_step_that_never_fails_fails() {
    run(Mode::NeverFails).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "result: the step failed with probe.bad")]
async fn test_step_that_always_fails_fails() {
    run(Mode::AlwaysFails).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "good_fixture")]
async fn test_good_fixture_must_expect_files() {
    let dir = tempfile::tempdir().expect("folder");
    let (good, bad) = fixtures(dir.path());
    step_suite(Arc::new(Probe(Mode::Copy)), bad, good).await;
}

#[tokio::test(start_paused = true)]
#[should_panic(expected = "bad_fixture")]
async fn test_bad_fixture_must_expect_a_code() {
    let dir = tempfile::tempdir().expect("folder");
    let (good, _) = fixtures(dir.path());
    step_suite(Arc::new(Probe(Mode::Copy)), good.clone(), good).await;
}
