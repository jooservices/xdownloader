//! Integration tests for the post-download step runner (`library::app::after`, XDWL-306).

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use xd_core::control::{
    Desired, Event, Events, Failure, Plan, Secret, SecretError, Secrets, Snapshot, State, Stop,
    Target,
};
use xd_core::lane::{Lane, Lanes};
use xd_core::source::Request;
use xd_core::step::{Step, StepContext, StepError};
use xd_feature_library::{
    Completed, CompletedLookup, ORDER, Runner, StepResult, opening_risk, prepare, result_of,
};
use xd_store_kit::{Pool, append, open, stored_events};

const CONTENT: &[u8] = b"hello world";
const SHA256_HELLO: &str = "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9";

struct UnusedDeps;

#[async_trait]
impl Secrets for UnusedDeps {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Denied)
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        Err(SecretError::Denied)
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Err(SecretError::Denied)
    }
}

#[async_trait]
impl Lanes for UnusedDeps {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        Vec::new()
    }
    async fn changed(&self) {}
}

enum StubOutcome {
    Pass,
    Replace(Vec<PathBuf>),
    Fail(Failure),
    CheckSha256,
}

struct StubStep {
    id: &'static str,
    log: Arc<Mutex<Vec<String>>>,
    seen_files: Arc<Mutex<Vec<Vec<PathBuf>>>>,
    outcome: StubOutcome,
}

impl StubStep {
    fn build(id: &'static str, log: Arc<Mutex<Vec<String>>>, outcome: StubOutcome) -> Arc<Self> {
        Arc::new(Self {
            id,
            log,
            seen_files: Arc::new(Mutex::new(Vec::new())),
            outcome,
        })
    }
}

#[async_trait]
impl Step for StubStep {
    fn id(&self) -> &str {
        self.id
    }

    async fn run(
        &self,
        files: Vec<PathBuf>,
        options: &Value,
        _cx: StepContext<'_>,
    ) -> Result<Vec<PathBuf>, StepError> {
        self.log.lock().unwrap().push(self.id.to_owned());
        self.seen_files.lock().unwrap().push(files.clone());
        match &self.outcome {
            StubOutcome::Pass => Ok(files),
            StubOutcome::Replace(next) => Ok(next.clone()),
            StubOutcome::Fail(failure) => Err(StepError {
                failure: failure.clone(),
                retryable: false,
            }),
            StubOutcome::CheckSha256 => check_sha256_stub(files, options),
        }
    }
}

fn check_sha256_stub(files: Vec<PathBuf>, options: &Value) -> Result<Vec<PathBuf>, StepError> {
    let Some(expected) = options
        .get("expected")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return Ok(files);
    };
    let expected = expected.to_ascii_lowercase();
    for file in &files {
        let data = std::fs::read(file).expect("file must exist");
        let actual = sha256_hex(&data);
        if actual != expected {
            return Err(StepError {
                failure: Failure::new("checksum.mismatch")
                    .with("expected", expected)
                    .with("actual", actual),
                retryable: false,
            });
        }
    }
    Ok(files)
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(data);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

struct MapLookup {
    items: Mutex<BTreeMap<String, (Snapshot, Vec<PathBuf>)>>,
}

impl MapLookup {
    fn new(items: Vec<(Snapshot, Vec<PathBuf>)>) -> Arc<Self> {
        let map = items
            .into_iter()
            .map(|(dl, files)| (dl.id.clone(), (dl, files)))
            .collect();
        Arc::new(Self {
            items: Mutex::new(map),
        })
    }
}

#[async_trait]
impl CompletedLookup for MapLookup {
    async fn lookup(&self, id: &str) -> Option<Completed> {
        let (download, files) = self.items.lock().unwrap().get(id)?.clone();
        Some(Completed {
            download,
            files,
            lanes: Arc::new(UnusedDeps),
        })
    }
}

fn completed_snapshot(id: &str, checksum_opt: Option<Value>) -> Snapshot {
    let mut request = Request::default();
    if let Some(checksum) = checksum_opt {
        request.options.insert(
            "downloads".into(),
            json!({ "extras": { "checksum": checksum } }),
        );
    }
    Snapshot {
        id: id.into(),
        name: "release.tar.gz".into(),
        target: Target::default(),
        request,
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
        revision: 7,
    }
}

async fn db() -> (tempfile::TempDir, Pool) {
    let dir = tempfile::tempdir().unwrap();
    let pool = open(&dir.path().join("engine.db")).await.unwrap();
    xd_store_kit::prepare(&pool).await.unwrap();
    prepare(&pool).await.unwrap();
    (dir, pool)
}

struct Rig {
    runner: Arc<Runner>,
    events_rx: broadcast::Receiver<Event>,
    _settings_tx: watch::Sender<Value>,
}

impl Rig {
    fn new(
        pool: &Pool,
        steps: Vec<Arc<dyn Step>>,
        settings: Value,
        items: Vec<(Snapshot, Vec<PathBuf>)>,
    ) -> Self {
        let (events_tx, events_rx) = broadcast::channel(8);
        let (settings_tx, settings_rx) = watch::channel(settings);
        let runner = Arc::new(Runner::new(
            pool.clone(),
            steps,
            Arc::new(UnusedDeps),
            Events(events_tx),
            settings_rx,
            MapLookup::new(items),
        ));
        Self {
            runner,
            events_rx,
            _settings_tx: settings_tx,
        }
    }

    async fn run_one(&self, download: Snapshot, files: Vec<PathBuf>) -> StepResult {
        let (_tx, stop_rx) = watch::channel(false);
        self.runner
            .run_download(
                &Completed {
                    download,
                    files,
                    lanes: Arc::new(UnusedDeps),
                },
                Stop(stop_rx),
            )
            .await
            .unwrap()
    }

    async fn emit_completed_and_wait(&mut self, pool: &Pool, id: &str) -> Event {
        let (stop_tx, stop_rx) = watch::channel(false);
        let task = tokio::spawn(self.runner.clone().listen(Stop(stop_rx)));

        let event_id = id.to_owned();
        pool.write(move |tx| {
            append(tx, &Event::Completed { id: event_id })?;
            Ok(())
        })
        .await
        .unwrap();

        let changed = tokio::time::timeout(Duration::from_secs(5), self.events_rx.recv())
            .await
            .expect("Changed event should arrive")
            .unwrap();

        stop_tx.send(true).unwrap();
        task.await.unwrap();
        changed
    }
}

#[tokio::test]
async fn test_wrong_checksum_keeps_file_marks_mismatched_and_shows_both_values_ac1() {
    let (dir, pool) = db().await;
    let file = dir.path().join("release.tar.gz");
    std::fs::write(&file, CONTENT).unwrap();

    let wrong = format!("{}0", &SHA256_HELLO[..SHA256_HELLO.len() - 1]);
    let dl = completed_snapshot(
        "dl_ac1",
        Some(json!({ "algorithm": "sha256", "value": wrong })),
    );

    let log = Arc::new(Mutex::new(Vec::new()));
    let steps: Vec<Arc<dyn Step>> = vec![
        StubStep::build("run", log.clone(), StubOutcome::Pass),
        StubStep::build("extract", log.clone(), StubOutcome::Pass),
        StubStep::build("checksum", log.clone(), StubOutcome::CheckSha256),
    ];

    let mut rig = Rig::new(
        &pool,
        steps,
        json!({
            "checksum": true,
            "signature": true,
            "scan": "off",
            "extract": true,
            "run": true
        }),
        vec![(dl, vec![file.clone()])],
    );

    let changed = rig.emit_completed_and_wait(&pool, "dl_ac1").await;
    assert_eq!(
        changed,
        Event::Changed {
            id: "dl_ac1".into(),
            revision: 7,
        }
    );

    // File is kept intact on disk.
    assert!(file.exists());
    assert_eq!(std::fs::read(&file).unwrap(), CONTENT);

    // State remains completed; library_result holds verified = mismatched and failure with both values.
    let stored = result_of(&pool, "dl_ac1")
        .await
        .unwrap()
        .expect("result row must exist");
    assert_eq!(stored.verified, "mismatched");
    assert_eq!(stored.scan, "unchecked");
    let failure = stored
        .failure
        .as_ref()
        .expect("mismatch failure must be stored");
    assert_eq!(failure.code, "checksum.mismatch");
    assert_eq!(failure.values.get("expected"), Some(&wrong));
    assert_eq!(
        failure.values.get("actual").map(String::as_str),
        Some(SHA256_HELLO)
    );

    // extract and run were left out after checksum mismatch.
    assert_eq!(*log.lock().unwrap(), vec!["checksum"]);

    // Opening refuses with 409 checksum.mismatch unless accept_risk is true.
    assert_eq!(opening_risk(&stored, false), Err(failure.clone()));
    assert_eq!(opening_risk(&stored, true), Ok(()));

    // Changed event was persisted in the outbox.
    let outbox = stored_events(&pool).await.unwrap();
    assert!(outbox.iter().any(|e| e.event == changed));
}

#[tokio::test]
async fn test_right_sha256_marks_verified_matched_ac2() {
    let (dir, pool) = db().await;
    let file = dir.path().join("release.tar.gz");
    std::fs::write(&file, CONTENT).unwrap();

    let dl = completed_snapshot(
        "dl_ac2",
        Some(json!({ "algorithm": "sha256", "value": SHA256_HELLO })),
    );
    let log = Arc::new(Mutex::new(Vec::new()));
    let steps: Vec<Arc<dyn Step>> = vec![StubStep::build(
        "checksum",
        log.clone(),
        StubOutcome::CheckSha256,
    )];

    let mut rig = Rig::new(
        &pool,
        steps,
        json!({ "checksum": true }),
        vec![(dl, vec![file])],
    );

    let changed = rig.emit_completed_and_wait(&pool, "dl_ac2").await;
    assert_eq!(
        changed,
        Event::Changed {
            id: "dl_ac2".into(),
            revision: 7,
        }
    );

    let stored = result_of(&pool, "dl_ac2")
        .await
        .unwrap()
        .expect("result row must exist");
    assert_eq!(stored.verified, "matched");
    assert_eq!(stored.scan, "unchecked");
    assert_eq!(stored.failure, None);
    assert_eq!(opening_risk(&stored, false), Ok(()));
}

#[tokio::test]
async fn test_steps_run_in_fixed_order_and_pass_extracted_files_to_run() {
    let (dir, pool) = db().await;
    let file = dir.path().join("pack.zip");
    let unpacked = dir.path().join("pack/readme.txt");
    std::fs::write(&file, CONTENT).unwrap();

    let dl = completed_snapshot(
        "dl_order",
        Some(json!({ "algorithm": "sha256", "value": SHA256_HELLO })),
    );
    let log = Arc::new(Mutex::new(Vec::new()));
    let run_step = StubStep::build("run", log.clone(), StubOutcome::Pass);
    // Register steps in reverse order to prove runner enforces ORDER.
    let steps: Vec<Arc<dyn Step>> = vec![
        run_step.clone(),
        StubStep::build(
            "extract",
            log.clone(),
            StubOutcome::Replace(vec![unpacked.clone()]),
        ),
        StubStep::build("scan", log.clone(), StubOutcome::Pass),
        StubStep::build("signature", log.clone(), StubOutcome::Pass),
        StubStep::build("checksum", log.clone(), StubOutcome::CheckSha256),
    ];
    let rig = Rig::new(
        &pool,
        steps,
        json!({
            "checksum": true,
            "signature": true,
            "scan": "auto",
            "extract": true,
            "run": { "program": "/usr/bin/true" }
        }),
        vec![],
    );

    let res = rig.run_one(dl, vec![file]).await;
    assert_eq!(*log.lock().unwrap(), ORDER);
    assert_eq!(res.verified, "matched");
    assert_eq!(res.scan, "clean");
    assert_eq!(res.failure, None);
    assert_eq!(*run_step.seen_files.lock().unwrap(), vec![vec![unpacked]]);
}

#[tokio::test]
async fn test_without_expected_value_verified_stays_unchecked() {
    let (dir, pool) = db().await;
    let file = dir.path().join("plain.bin");
    std::fs::write(&file, CONTENT).unwrap();

    let log = Arc::new(Mutex::new(Vec::new()));
    let steps: Vec<Arc<dyn Step>> = vec![StubStep::build(
        "checksum",
        log.clone(),
        StubOutcome::CheckSha256,
    )];
    let rig = Rig::new(&pool, steps, json!({}), vec![]);
    let res = rig
        .run_one(completed_snapshot("dl_plain", None), vec![file])
        .await;

    assert_eq!(res.verified, "unchecked");
    assert_eq!(res.scan, "unchecked");
    assert_eq!(res.failure, None);
}

#[tokio::test]
async fn test_failure_priority_keeps_most_dangerous_scan_signature_checksum() {
    let (dir, pool) = db().await;
    let file = dir.path().join("bad.bin");
    std::fs::write(&file, CONTENT).unwrap();

    let wrong = "0".repeat(64);
    let virus = Failure::new("scan.infected").with("name", "Eicar");
    let bad_sig = Failure::new("signature.invalid").with("key", "KEY1");
    let settings = json!({
        "checksum": true,
        "signature": true,
        "scan": "clamav",
        "extract": true,
        "run": true
    });

    let log = Arc::new(Mutex::new(Vec::new()));
    let steps: Vec<Arc<dyn Step>> = vec![
        StubStep::build("checksum", log.clone(), StubOutcome::CheckSha256),
        StubStep::build("signature", log.clone(), StubOutcome::Fail(bad_sig.clone())),
        StubStep::build("scan", log.clone(), StubOutcome::Fail(virus.clone())),
        StubStep::build("extract", log.clone(), StubOutcome::Pass),
        StubStep::build("run", log.clone(), StubOutcome::Pass),
    ];
    let rig = Rig::new(&pool, steps, settings.clone(), vec![]);
    let res = rig
        .run_one(
            completed_snapshot(
                "dl_prio_all",
                Some(json!({ "algorithm": "sha256", "value": wrong })),
            ),
            vec![file.clone()],
        )
        .await;

    assert_eq!(*log.lock().unwrap(), vec!["checksum", "signature", "scan"]);
    assert_eq!(res.verified, "mismatched");
    assert_eq!(res.scan, "infected");
    assert_eq!(res.failure, Some(virus.clone()));
    assert_eq!(opening_risk(&res, false), Err(virus));
    assert_eq!(opening_risk(&res, true), Ok(()));

    // Signature beats checksum when scan is clean.
    let log2 = Arc::new(Mutex::new(Vec::new()));
    let steps2: Vec<Arc<dyn Step>> = vec![
        StubStep::build("checksum", log2.clone(), StubOutcome::CheckSha256),
        StubStep::build(
            "signature",
            log2.clone(),
            StubOutcome::Fail(bad_sig.clone()),
        ),
        StubStep::build("scan", log2.clone(), StubOutcome::Pass),
        StubStep::build("extract", log2.clone(), StubOutcome::Pass),
        StubStep::build("run", log2.clone(), StubOutcome::Pass),
    ];
    let rig2 = Rig::new(&pool, steps2, settings, vec![]);
    let res2 = rig2
        .run_one(
            completed_snapshot(
                "dl_prio_sig",
                Some(json!({ "algorithm": "sha256", "value": wrong })),
            ),
            vec![file],
        )
        .await;

    assert_eq!(*log2.lock().unwrap(), vec!["checksum", "signature", "scan"]);
    assert_eq!(res2.verified, "mismatched");
    assert_eq!(res2.scan, "clean");
    assert_eq!(res2.failure, Some(bad_sig.clone()));
    assert_eq!(opening_risk(&res2, false), Err(bad_sig));
    assert_eq!(opening_risk(&res2, true), Ok(()));
}

#[tokio::test]
async fn test_disabled_steps_extract_failure_direct_options_and_missing_row() {
    let (dir, pool) = db().await;
    assert_eq!(result_of(&pool, "nonexistent").await.unwrap(), None);

    let file = dir.path().join("item.zip");
    std::fs::write(&file, CONTENT).unwrap();

    // Direct request.options["checksum"] format and extract failure skipping run.
    let mut dl = completed_snapshot("dl_direct", None);
    dl.request.options.insert(
        "checksum".into(),
        json!({ "algorithm": "sha256", "expected": SHA256_HELLO }),
    );
    dl.request
        .options
        .insert("run".into(), json!({ "program": "/usr/bin/true" }));

    let log = Arc::new(Mutex::new(Vec::new()));
    let extract_err = Failure::new("extract.damaged");
    let steps: Vec<Arc<dyn Step>> = vec![
        StubStep::build("checksum", log.clone(), StubOutcome::CheckSha256),
        StubStep::build(
            "extract",
            log.clone(),
            StubOutcome::Fail(extract_err.clone()),
        ),
        StubStep::build("run", log.clone(), StubOutcome::Pass),
    ];
    let rig = Rig::new(
        &pool,
        steps,
        json!({ "checksum": true, "extract": true }),
        vec![],
    );
    let res = rig.run_one(dl, vec![file.clone()]).await;

    assert_eq!(*log.lock().unwrap(), vec!["checksum", "extract"]);
    assert_eq!(res.verified, "matched");
    assert_eq!(res.failure, Some(extract_err));
    assert_eq!(opening_risk(&res, false), Ok(()));

    // When checksum is switched off, nothing runs for checksum and verified stays unchecked.
    let log_off = Arc::new(Mutex::new(Vec::new()));
    let steps_off: Vec<Arc<dyn Step>> = vec![
        StubStep::build("checksum", log_off.clone(), StubOutcome::CheckSha256),
        StubStep::build(
            "scan",
            log_off.clone(),
            StubOutcome::Fail(Failure::new("scan.no_scanner")),
        ),
        StubStep::build("run", log_off.clone(), StubOutcome::Pass),
    ];
    let rig_off = Rig::new(
        &pool,
        steps_off,
        json!({
            "checksum": false,
            "signature": false,
            "scan": "auto",
            "extract": false,
            "run": false
        }),
        vec![],
    );
    let res_off = rig_off
        .run_one(
            completed_snapshot(
                "dl_off",
                Some(json!({ "algorithm": "sha256", "value": "bad" })),
            ),
            vec![file],
        )
        .await;

    assert_eq!(*log_off.lock().unwrap(), vec!["scan"]);
    assert_eq!(res_off.verified, "unchecked");
    assert_eq!(res_off.scan, "none");
    assert_eq!(res_off.failure, Some(Failure::new("scan.no_scanner")));
}

#[tokio::test]
async fn test_listener_ignores_non_completed_events_and_missing_downloads() {
    let (_dir, pool) = db().await;
    let rig = Rig::new(&pool, Vec::new(), json!({}), vec![]);

    let (_tx, stop_rx) = watch::channel(false);
    let non_completed = xd_store_kit::StoredEvent {
        id: 1,
        at: 0,
        event: Event::Changed {
            id: "dl_x".into(),
            revision: 1,
        },
    };
    rig.runner
        .handle(&non_completed, Stop(stop_rx.clone()))
        .await
        .unwrap();

    let missing_dl = xd_store_kit::StoredEvent {
        id: 2,
        at: 0,
        event: Event::Completed {
            id: "dl_gone".into(),
        },
    };
    rig.runner.handle(&missing_dl, Stop(stop_rx)).await.unwrap();
    assert_eq!(result_of(&pool, "dl_gone").await.unwrap(), None);

    // opening_risk fallbacks when failure is absent.
    let infected_no_failure = StepResult {
        verified: "unchecked".into(),
        scan: "infected".into(),
        failure: None,
    };
    assert_eq!(
        opening_risk(&infected_no_failure, false),
        Err(Failure::new("scan.infected"))
    );
    let mismatched_no_failure = StepResult {
        verified: "mismatched".into(),
        scan: "unchecked".into(),
        failure: None,
    };
    assert_eq!(
        opening_risk(&mismatched_no_failure, false),
        Err(Failure::new("checksum.mismatch"))
    );
}

#[tokio::test]
async fn test_non_security_failures_empty_expected_run_options_and_damaged_row() {
    let (dir, pool) = db().await;
    let file = dir.path().join("other.bin");
    std::fs::write(&file, CONTENT).unwrap();

    // Non-security failures follow scan > signature > checksum > run, and lower rank does not overwrite.
    let log = Arc::new(Mutex::new(Vec::new()));
    let steps: Vec<Arc<dyn Step>> = vec![
        StubStep::build(
            "checksum",
            log.clone(),
            StubOutcome::Fail(Failure::new("disk.failed")),
        ),
        StubStep::build(
            "signature",
            log.clone(),
            StubOutcome::Fail(Failure::new("signature.unreadable")),
        ),
        StubStep::build(
            "run",
            log.clone(),
            StubOutcome::Fail(Failure::new("run.exit_code").with("code", 2)),
        ),
    ];
    let rig = Rig::new(
        &pool,
        steps,
        json!({ "checksum": true, "signature": true, "run": true }),
        vec![],
    );
    let dl = completed_snapshot(
        "dl_nonsec",
        Some(json!({ "algorithm": "sha256", "value": "   " })),
    );
    let res = rig.run_one(dl, vec![file]).await;
    assert_eq!(res.verified, "unchecked");
    assert_eq!(res.failure, Some(Failure::new("signature.unreadable")));

    // Corrupt failure_json in library_result surfaces as StoreError::Damaged.
    pool.write(|tx| {
        tx.execute(
            "INSERT OR REPLACE INTO library_result(download_id, verified, scan, failure_json) \
             VALUES ('dl_corrupt', 'unchecked', 'unchecked', '{not json')",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let err = result_of(&pool, "dl_corrupt").await.unwrap_err();
    assert!(matches!(err, xd_store_kit::StoreError::Damaged(_)));

    // Per-download run options enable and configure the run step when extract is off.
    let run_log = Arc::new(Mutex::new(Vec::new()));
    let run_rig = Rig::new(
        &pool,
        vec![StubStep::build("run", run_log.clone(), StubOutcome::Pass)],
        json!({}),
        vec![],
    );
    let mut run_dl = completed_snapshot("dl_run_opt", None);
    run_dl
        .request
        .options
        .insert("run".into(), json!({ "program": "/usr/bin/true" }));
    run_rig.run_one(run_dl, Vec::new()).await;
    assert_eq!(*run_log.lock().unwrap(), vec!["run"]);

    // Unprepared database returns a StoreError::Sql from result_of.
    let raw_pool = open(&dir.path().join("raw.db")).await.unwrap();
    assert!(matches!(
        result_of(&raw_pool, "x").await,
        Err(xd_store_kit::StoreError::Sql(_))
    ));
}
