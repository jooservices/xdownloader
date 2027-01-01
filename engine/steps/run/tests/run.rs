//! Cases of XDWL-314 (E6.3.3). The probe program is `probe/main.rs`; it works the same on every OS.
use async_trait::async_trait;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;
use xd_core::control::{Secret, SecretError, Secrets, Snapshot, State, Stop};
use xd_core::lane::{Lane, Lanes};
use xd_core::step::{Step, StepContext, StepError};
use xd_step_run::{Run, RunOptions, arguments};

const PROBE: &str = env!("CARGO_BIN_EXE_xd-run-probe");

struct NoSecrets;
#[async_trait]
impl Secrets for NoSecrets {
    async fn open(&self, _: &str) -> Result<Secret, SecretError> {
        Err(SecretError::Missing)
    }
    async fn put(&self, name: &str, _: Secret) -> Result<String, SecretError> {
        Ok(name.into())
    }
    async fn remove(&self, _: &str) -> Result<(), SecretError> {
        Ok(())
    }
}

struct NoLanes;
#[async_trait]
impl Lanes for NoLanes {
    fn allowed(&self) -> Vec<Arc<dyn Lane>> {
        Vec::new()
    }
    async fn changed(&self) {}
}

fn snapshot() -> Snapshot {
    Snapshot {
        id: "dl_00000000000000000000000000".into(),
        name: "file".into(),
        target: Default::default(),
        request: Default::default(),
        desired: Default::default(),
        state: State::Running,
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

/// Runs the step with a stop signal that stays quiet.
async fn run(files: Vec<PathBuf>, options: serde_json::Value) -> Result<Vec<PathBuf>, StepError> {
    let (_quiet, rx) = watch::channel(false);
    run_with(files, options, Stop(rx)).await
}

async fn run_with(
    files: Vec<PathBuf>,
    options: serde_json::Value,
    stop: Stop,
) -> Result<Vec<PathBuf>, StepError> {
    let download = snapshot();
    let cx = StepContext {
        download: &download,
        secrets: &NoSecrets,
        lanes: &NoLanes,
        stop,
    };
    Run.run(files, &options, cx).await
}

/// A folder of its own for the files a probe writes next to itself. It is below the target
/// folder, so a hard link to the probe works there.
fn folder() -> tempfile::TempDir {
    tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
}

/// The probe under an own name in an own folder. A link, not a copy: a program that was just
/// written cannot always be started while other tests start programs in parallel (Linux: "text
/// file busy"). The copy is the way out when the system cannot link.
fn probe_copy(dir: &Path) -> PathBuf {
    let copy = dir.join(if cfg!(windows) { "probe.exe" } else { "probe" });
    fs::hard_link(PROBE, &copy)
        .or_else(|_| fs::copy(PROBE, &copy).map(|_| ()))
        .expect("a link or copy of the probe");
    copy
}

fn side(program: &Path, kind: &str) -> PathBuf {
    let mut name: OsString = program.as_os_str().to_owned();
    name.push(".");
    name.push(kind);
    PathBuf::from(name)
}

fn options(program: &Path, args: &[&str], timeout_secs: u32) -> serde_json::Value {
    serde_json::json!({
        "program": program.to_string_lossy(),
        "args": args,
        "timeout_secs": timeout_secs,
    })
}

fn code(error: &StepError) -> &str {
    &error.failure.code
}

fn value<'a>(error: &'a StepError, key: &str) -> &'a str {
    error.failure.values.get(key).expect("value").as_str()
}

fn failure(error: &StepError) -> (&str, bool) {
    (code(error), error.retryable)
}

fn file(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

// ---- AC1: the name is data ----

#[tokio::test]
async fn file_name_with_quotes_is_one_argument_ac1() {
    let dir = folder();
    let program = probe_copy(dir.path());
    let evil = file("a\"; calc.exe & .pdf");
    let options = options(&program, &["--in", "{file}"], 30);

    let files = run(vec![evil.clone()], options).await.unwrap();

    assert_eq!(files, vec![evil.clone()]);
    let seen = fs::read_to_string(side(&program, "out")).unwrap();
    let lines: Vec<&str> = seen.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "--in");
    assert_eq!(lines[1], evil.to_string_lossy());
}

#[test]
fn arguments_replace_the_placeholder_by_exactly_one_argument() {
    let evil = file("a\"; calc.exe & .pdf");
    let got = arguments(&["--in".into(), "{file}".into()], &evil);
    assert_eq!(
        got,
        vec![OsString::from("--in"), evil.clone().into_os_string()]
    );
}

#[test]
fn arguments_keep_spaces_and_shell_characters_in_one_argument() {
    let tricky = file("x y;z|$(q) `r` && s.txt");
    let got = arguments(&["{file}".into()], &tricky);
    assert_eq!(got, vec![tricky.into_os_string()]);
}

#[test]
fn arguments_without_a_placeholder_stay_as_they_are() {
    let got = arguments(&["-v".into(), "".into()], &file("f"));
    assert_eq!(got, vec![OsString::from("-v"), OsString::new()]);
}

#[test]
fn arguments_replace_a_placeholder_inside_an_argument_and_every_repeat() {
    let f = file("f.bin");
    let got = arguments(&["--in={file}".into(), "{file}:{file}".into()], &f);
    let mut twice = f.clone().into_os_string();
    twice.push(":");
    twice.push(&f);
    let mut inside = OsString::from("--in=");
    inside.push(&f);
    assert_eq!(got, vec![inside, twice]);
}

#[test]
fn arguments_of_nothing_are_nothing() {
    assert!(arguments(&[], &file("f")).is_empty());
}

// ---- AC2: the limit ----

#[tokio::test]
async fn command_that_never_ends_is_stopped_at_the_limit_ac2() {
    let dir = folder();
    let program = probe_copy(dir.path());

    let error = run(vec![file("f")], options(&program, &["hang"], 1))
        .await
        .unwrap_err();

    assert_eq!(failure(&error), ("run.timeout", false));
    assert_eq!(value(&error, "seconds"), "1");
}

#[tokio::test]
async fn children_of_the_command_are_stopped_with_it() {
    let dir = folder();
    let program = probe_copy(dir.path());
    let beat = side(&program, "beat");

    let error = run(vec![file("f")], options(&program, &["tree"], 2))
        .await
        .unwrap_err();

    assert_eq!(code(&error), "run.timeout");
    let before = fs::metadata(&beat)
        .expect("the child beat while it lived")
        .len();
    assert!(before > 0);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        fs::metadata(&beat).unwrap().len(),
        before,
        "a child lives on"
    );
}

#[tokio::test]
async fn stop_signal_ends_the_command_and_its_tree() {
    let dir = folder();
    let program = probe_copy(dir.path());
    let beat = side(&program, "beat");
    let (stopper, rx) = watch::channel(false);
    let options = options(&program, &["tree"], 60);
    let task = tokio::spawn(async move { run_with(vec![file("f")], options, Stop(rx)).await });

    // The command is told to stop only once its child has beaten: that event, not a clock.
    while fs::metadata(&beat).map_or(0, |seen| seen.len()) == 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stopper.send(true).unwrap();
    let error = task.await.unwrap().unwrap_err();

    assert_eq!(failure(&error), ("run.stopped", true));
    let before = fs::metadata(&beat).expect("the child beat").len();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        fs::metadata(&beat).unwrap().len(),
        before,
        "a child lives on"
    );
}

// ---- results of the program ----

#[tokio::test]
async fn exit_code_zero_returns_the_files_unchanged() {
    let files = vec![file("one"), file("two")];
    let got = run(files.clone(), options(Path::new(PROBE), &["exit", "0"], 30))
        .await
        .unwrap();
    assert_eq!(got, files);
}

#[tokio::test]
async fn exit_code_other_than_zero_is_a_failure_with_the_code() {
    let error = run(
        vec![file("f")],
        options(Path::new(PROBE), &["exit", "7"], 30),
    )
    .await
    .unwrap_err();
    assert_eq!(failure(&error), ("run.exit_code", false));
    assert_eq!(value(&error, "code"), "7");
}

#[tokio::test]
async fn the_program_runs_once_per_file_in_order_and_the_first_failure_ends_it() {
    let dir = folder();
    let program = probe_copy(dir.path());
    let files = vec![file("one"), file("two")];

    run(files.clone(), options(&program, &["{file}"], 30))
        .await
        .unwrap();

    let seen = fs::read_to_string(side(&program, "out")).unwrap();
    let want: Vec<String> = files
        .iter()
        .map(|f| f.to_string_lossy().into_owned())
        .collect();
    assert_eq!(seen.lines().collect::<Vec<_>>(), want);

    let failing = options(Path::new(PROBE), &["exit", "2", "{file}"], 30);
    let error = run(files, failing).await.unwrap_err();
    assert_eq!(code(&error), "run.exit_code");
}

#[tokio::test]
async fn no_files_means_no_run() {
    let dir = folder();
    let program = probe_copy(dir.path());
    let got = run(Vec::new(), options(&program, &["x"], 30))
        .await
        .unwrap();
    assert!(got.is_empty());
    assert!(!side(&program, "out").exists());
}

// ---- refused before anything starts ----

async fn not_started(options: serde_json::Value) -> StepError {
    let error = run(vec![file("f")], options).await.unwrap_err();
    assert_eq!(failure(&error), ("run.not_started", false));
    error
}

#[tokio::test]
async fn program_that_does_not_exist_is_not_started() {
    let missing = file("xd-no-such-dir").join("missing-program");
    let error = not_started(options(&missing, &[], 30)).await;
    assert_eq!(value(&error, "reason"), "spawn");
}

#[tokio::test]
async fn relative_program_is_not_started() {
    let error = not_started(options(Path::new("probe"), &[], 30)).await;
    assert_eq!(value(&error, "reason"), "relative");
}

#[tokio::test]
async fn shell_scripts_are_not_started() {
    for name in [
        "a.bat", "a.cmd", "A.BAT", "b.Cmd", "c.bat.", "d.cmd ", "e.bat. .",
    ] {
        let error = not_started(options(&file(name), &[], 30)).await;
        assert_eq!(value(&error, "reason"), "shell_script", "{name}");
    }
}

#[tokio::test]
async fn other_extensions_are_not_taken_for_scripts() {
    let error = not_started(options(&file("a.batch"), &[], 30)).await;
    assert_eq!(value(&error, "reason"), "spawn");
}

#[tokio::test]
async fn options_that_do_not_fit_are_not_started() {
    let error = not_started(serde_json::json!("probe")).await;
    assert_eq!(value(&error, "reason"), "options");
    let error = not_started(serde_json::json!({ "args": [] })).await;
    assert_eq!(value(&error, "reason"), "options");
}

#[tokio::test]
async fn a_limit_of_zero_is_not_started() {
    let error = not_started(options(Path::new(PROBE), &[], 0)).await;
    assert_eq!(value(&error, "reason"), "timeout");
}

#[tokio::test]
async fn failures_never_carry_the_path_of_the_program_or_the_file() {
    let secret = file("xd-private-folder").join("missing-program");
    let error = not_started(options(&secret, &["{file}"], 30)).await;
    for v in error.failure.values.values() {
        assert!(!v.contains("xd-private-folder"), "{v}");
    }
}

// ---- the step itself ----

#[test]
fn options_have_a_default_limit_of_600_seconds_and_no_arguments() {
    let o: RunOptions = serde_json::from_value(serde_json::json!({ "program": "/p" })).unwrap();
    assert_eq!(o.timeout_secs, 600);
    assert!(o.args.is_empty());
    assert_eq!(o.program, PathBuf::from("/p"));
}

#[test]
fn the_step_has_a_stable_id_and_a_schema_of_its_options() {
    assert_eq!(Run.id(), "run");
    let schema: serde_json::Value = serde_json::from_str(Run.options_schema()).unwrap();
    assert_eq!(schema["required"], serde_json::json!(["program"]));
    assert_eq!(schema["properties"]["timeout_secs"]["default"], 600);
}
