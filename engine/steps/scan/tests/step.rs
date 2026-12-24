//! The step with fake scanners, settings and sink: nothing real is started.
use async_trait::async_trait;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::sync::watch;
use xd_core::{
    control::{Failure, Secret, SecretError, Secrets, Snapshot, State, Stop},
    lane::{Lane, Lanes},
    step::{Step, StepContext, StepError},
};
use xd_step_scan::{Finding, Mode, ScanSettings, ScanSink, ScanState, ScanStep, Scanner};

struct Settings(Mode);
#[async_trait]
impl ScanSettings for Settings {
    async fn mode(&self) -> Mode {
        self.0
    }
}

#[derive(Default)]
struct Sink(Mutex<Vec<String>>);
#[async_trait]
impl ScanSink for Sink {
    async fn record(&self, download: &str, state: &ScanState) {
        self.0
            .lock()
            .unwrap()
            .push(format!("record {download} {}", state.as_str()));
    }
    async fn log(&self, download: &str, code: &str) {
        self.0
            .lock()
            .unwrap()
            .push(format!("log {download} {code}"));
    }
}
impl Sink {
    fn lines(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
}

/// Answers by the file name: `virus` is infected, `none` has no scanner, `broken` fails.
struct Fake {
    name: &'static str,
    seen: Mutex<Vec<String>>,
}
impl Fake {
    fn new(name: &'static str) -> Arc<Self> {
        Arc::new(Self {
            name,
            seen: Mutex::default(),
        })
    }
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}
#[async_trait]
impl Scanner for Fake {
    async fn scan(&self, file: &Path, _stop: Stop) -> Result<Finding, StepError> {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        self.seen
            .lock()
            .unwrap()
            .push(format!("{}:{name}", self.name));
        match name.as_str() {
            "virus" => Ok(Finding::Infected {
                name: "Eicar-Test".into(),
            }),
            "none" => Ok(Finding::NoScanner),
            "broken" => Err(StepError {
                failure: Failure::new("scan.failed"),
                retryable: true,
            }),
            _ => Ok(Finding::Clean),
        }
    }
}

struct NoSecrets;
#[async_trait]
impl Secrets for NoSecrets {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Missing)
    }
    async fn put(&self, _: &str, _: Secret) -> Result<String, SecretError> {
        Err(SecretError::Denied)
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Err(SecretError::Missing)
    }
}
struct NoLanes;
#[async_trait]
impl Lanes for NoLanes {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        vec![]
    }
    async fn changed(&self) {}
}

fn snapshot() -> Snapshot {
    Snapshot {
        id: "dl_01".into(),
        name: "file".into(),
        target: Default::default(),
        request: Default::default(),
        desired: Default::default(),
        state: State::Completed,
        hold: None,
        paused_by: None,
        done: 0,
        size: None,
        owner: "local".into(),
        by: "user".into(),
        group: None,
        plan: Default::default(),
        failure: None,
        added_at: 0,
        revision: 1,
    }
}

struct Rig {
    step: ScanStep,
    sink: Arc<Sink>,
    defender: Arc<Fake>,
    clamav: Arc<Fake>,
    _stop: watch::Sender<bool>,
    stop: Stop,
}

fn rig(mode: Mode, prefer_defender: bool) -> Rig {
    let sink = Arc::new(Sink::default());
    let defender = Fake::new("defender");
    let clamav = Fake::new("clamav");
    let (tx, rx) = watch::channel(false);
    Rig {
        step: ScanStep::new(
            Arc::new(Settings(mode)),
            sink.clone(),
            defender.clone(),
            clamav.clone(),
            prefer_defender,
        ),
        sink,
        defender,
        clamav,
        _stop: tx,
        stop: Stop(rx),
    }
}

async fn run(rig: &Rig, names: &[&str]) -> Result<Vec<PathBuf>, StepError> {
    let files: Vec<PathBuf> = names.iter().map(PathBuf::from).collect();
    let download = snapshot();
    rig.step
        .run(
            files,
            &serde_json::json!({}),
            StepContext {
                download: &download,
                secrets: &NoSecrets,
                lanes: &NoLanes,
                stop: rig.stop.clone(),
            },
        )
        .await
}

#[tokio::test]
async fn it_has_a_stable_id_and_no_options() {
    let rig = rig(Mode::Off, true);
    assert_eq!(rig.step.id(), "scan");
    assert_eq!(rig.step.options_schema(), "{}");
}

#[tokio::test]
async fn off_scans_nothing_and_says_nothing() {
    let rig = rig(Mode::Off, true);
    let out = run(&rig, &["a", "b"]).await.unwrap();
    assert_eq!(out, vec![PathBuf::from("a"), PathBuf::from("b")]);
    assert!(rig.defender.seen().is_empty() && rig.clamav.seen().is_empty());
    assert!(rig.sink.lines().is_empty());
}

#[tokio::test]
async fn clean_files_are_stored_as_clean_and_passed_on() {
    let rig = rig(Mode::Defender, false);
    let out = run(&rig, &["a", "b"]).await.unwrap();
    assert_eq!(out, vec![PathBuf::from("a"), PathBuf::from("b")]);
    assert_eq!(rig.defender.seen(), ["defender:a", "defender:b"]);
    assert!(rig.clamav.seen().is_empty());
    assert_eq!(rig.sink.lines(), ["record dl_01 clean"]);
}

#[tokio::test]
async fn clamav_mode_uses_clamav() {
    let rig = rig(Mode::ClamAv, true);
    run(&rig, &["a"]).await.unwrap();
    assert_eq!(rig.clamav.seen(), ["clamav:a"]);
    assert!(rig.defender.seen().is_empty());
}

#[tokio::test]
async fn auto_uses_the_scanner_that_belongs_to_the_system() {
    let on_windows = rig(Mode::Auto, true);
    run(&on_windows, &["a"]).await.unwrap();
    assert_eq!(on_windows.defender.seen(), ["defender:a"]);
    let elsewhere = rig(Mode::Auto, false);
    run(&elsewhere, &["a"]).await.unwrap();
    assert_eq!(elsewhere.clamav.seen(), ["clamav:a"]);
}

#[tokio::test]
async fn a_virus_ends_the_step_with_its_name_and_stops_scanning() {
    let rig = rig(Mode::ClamAv, false);
    let err = run(&rig, &["a", "virus", "b"]).await.unwrap_err();
    assert_eq!(
        err,
        StepError {
            failure: Failure::new("scan.infected").with("name", "Eicar-Test"),
            retryable: false
        }
    );
    assert_eq!(rig.clamav.seen(), ["clamav:a", "clamav:virus"]);
    assert_eq!(rig.sink.lines(), ["record dl_01 infected"]);
}

#[tokio::test]
async fn no_scanner_is_logged_and_the_file_is_not_clean() {
    let rig = rig(Mode::Auto, false);
    let out = run(&rig, &["none", "b"]).await.unwrap();
    assert_eq!(out, vec![PathBuf::from("none"), PathBuf::from("b")]);
    assert_eq!(rig.clamav.seen(), ["clamav:none"]);
    assert_eq!(
        rig.sink.lines(),
        ["record dl_01 none", "log dl_01 scan.no_scanner"]
    );
}

#[tokio::test]
async fn a_failed_scan_is_logged_and_passed_up_without_a_state() {
    let rig = rig(Mode::Defender, false);
    let err = run(&rig, &["broken"]).await.unwrap_err();
    assert_eq!(err.failure.code, "scan.failed");
    assert!(err.retryable);
    assert_eq!(rig.sink.lines(), ["log dl_01 scan.failed"]);
}

#[tokio::test]
async fn nothing_to_scan_is_not_clean() {
    let rig = rig(Mode::Defender, false);
    assert_eq!(run(&rig, &[]).await.unwrap(), Vec::<PathBuf>::new());
    assert!(rig.sink.lines().is_empty());
}

#[tokio::test]
async fn the_real_scanners_are_wired_by_system() {
    let sink = Arc::new(Sink::default());
    let step = ScanStep::system(Arc::new(Settings(Mode::Off)), sink.clone());
    assert_eq!(step.id(), "scan");
}

#[test]
fn settings_words_become_modes() {
    assert_eq!(Mode::from_setting("off"), Some(Mode::Off));
    assert_eq!(Mode::from_setting("defender"), Some(Mode::Defender));
    assert_eq!(Mode::from_setting("clamav"), Some(Mode::ClamAv));
    assert_eq!(Mode::from_setting("auto"), Some(Mode::Auto));
    assert_eq!(Mode::from_setting("other"), None);
}

#[test]
fn states_have_their_words() {
    assert_eq!(ScanState::Clean.as_str(), "clean");
    assert_eq!(
        ScanState::Infected { name: "x".into() }.as_str(),
        "infected"
    );
    assert_eq!(ScanState::None.as_str(), "none");
}
