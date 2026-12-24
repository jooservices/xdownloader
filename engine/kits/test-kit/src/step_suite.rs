//! The shared suite every Step has to pass: result, coded failure, stop, input untouched.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;
use tokio::sync::watch;
use xd_core::control::{
    Desired, Plan, Secret, SecretError, Secrets, Snapshot, State, Stop, Target,
};
use xd_core::lane::{Lane, Lanes};
use xd_core::source::Request;
use xd_core::step::{Step, StepContext, StepError};

const STOP_LIMIT: Duration = Duration::from_secs(5);

/// One run of a step: the files it gets, its options and what must come out.
#[derive(Clone, Debug)]
pub struct Fixture {
    /// Complete files the step works on.
    pub files: Vec<PathBuf>,
    /// Options of the step.
    pub options: Value,
    /// The files for the next step, or the code of the failure.
    pub expect: Result<Vec<PathBuf>, &'static str>,
}

struct NoSecrets;

#[async_trait]
impl Secrets for NoSecrets {
    async fn open(&self, _reference: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Missing)
    }
    async fn put(&self, _name: &str, _secret: Secret) -> Result<String, SecretError> {
        Err(SecretError::Denied)
    }
    async fn remove(&self, _reference: &str) -> Result<(), SecretError> {
        Err(SecretError::Missing)
    }
}

struct NoLanes;

#[async_trait]
impl Lanes for NoLanes {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        Vec::new()
    }
    async fn changed(&self) {
        std::future::pending::<()>().await;
    }
}

fn download() -> Snapshot {
    Snapshot {
        id: "dl_00000000000000000000000000".into(),
        name: "file.bin".into(),
        target: Target::default(),
        request: Request::default(),
        desired: Desired::Running,
        state: State::Completed,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Plan::default(),
        failure: None,
        added_at: 0,
        revision: 1,
    }
}

fn shown(paths: &[PathBuf]) -> String {
    let parts: Vec<String> = paths
        .iter()
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .collect();
    parts.join(", ")
}

/// What a file holds, or `None` when it cannot be read.
fn content(path: &Path) -> Option<Vec<u8>> {
    fs::read(path).ok()
}

fn contents(files: &[PathBuf]) -> Vec<Option<Vec<u8>>> {
    files.iter().map(|file| content(file)).collect()
}

async fn run_once(
    step: &dyn Step,
    fixture: &Fixture,
    stopped: bool,
) -> Result<Vec<PathBuf>, StepError> {
    let (sender, receiver) = watch::channel(stopped);
    let snapshot = download();
    let cx = StepContext {
        download: &snapshot,
        secrets: &NoSecrets,
        lanes: &NoLanes,
        stop: Stop(receiver),
    };
    let result = step.run(fixture.files.clone(), &fixture.options, cx).await;
    drop(sender);
    result
}

fn check_result(result: Result<Vec<PathBuf>, StepError>, expect: &Result<Vec<PathBuf>, &str>) {
    match (result, expect) {
        (Ok(files), Ok(wanted)) => assert!(
            files == *wanted,
            "result: got [{}], wanted [{}]",
            shown(&files),
            shown(wanted)
        ),
        (Err(error), Err(code)) => assert_eq!(
            error.failure.code, *code,
            "coded_failure: the step failed with another code"
        ),
        (Ok(_), Err(code)) => panic!("coded_failure: the step worked, wanted {code}"),
        (Err(error), Ok(_)) => panic!("result: the step failed with {}", error.failure.code),
    }
}

async fn check_fixture(step: &dyn Step, fixture: &Fixture) {
    let before = contents(&fixture.files);
    let result = run_once(step, fixture, false).await;
    check_result(result, &fixture.expect);
    assert!(
        before == contents(&fixture.files),
        "input_untouched: a file of the input changed"
    );
}

async fn check_stop(step: &dyn Step, fixture: &Fixture) {
    let run = run_once(step, fixture, true);
    assert!(
        tokio::time::timeout(STOP_LIMIT, run).await.is_ok(),
        "stop_within_5_s"
    );
}

/// Runs the shared checks on one step.
///
/// `good` must work and `bad` must fail with the code in its `expect`. Each run must leave its
/// input files as they were, and a step that is told to stop must end within 5 seconds.
///
/// # Panics
/// With the name of the first rule the step breaks: `good_fixture`, `bad_fixture`, `result`,
/// `coded_failure`, `input_untouched` or `stop_within_5_s`.
pub async fn step_suite(step: Arc<dyn Step>, good: Fixture, bad: Fixture) {
    assert!(good.expect.is_ok(), "good_fixture: it must expect files");
    assert!(bad.expect.is_err(), "bad_fixture: it must expect a code");
    check_fixture(step.as_ref(), &good).await;
    check_fixture(step.as_ref(), &bad).await;
    check_stop(step.as_ref(), &good).await;
}
