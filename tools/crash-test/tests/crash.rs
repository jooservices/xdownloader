//! The tool as a user runs it: against the real engine program, and against a stand-in whose
//! writer can be made to skip a block (tests/fake/engine.rs).
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::Once;

use tempfile::TempDir;

const FAKE: &str = env!("CARGO_BIN_EXE_fake-engine");
const SMALL: &str = "300KB";

fn tool() -> Command {
    Command::new(env!("CARGO_BIN_EXE_crash-test"))
}

/// The real engine program. It is a program of another package, and `cargo test -p crash-test` does
/// not build it, so it is built beside the tool when it is not there.
fn engine() -> PathBuf {
    static BUILD: Once = Once::new();
    let tool = PathBuf::from(env!("CARGO_BIN_EXE_crash-test"));
    let path = tool.with_file_name(format!("xdownloader{}", std::env::consts::EXE_SUFFIX));
    BUILD.call_once(|| {
        let target = path
            .parent()
            .and_then(Path::parent)
            .expect("a target folder");
        let mut build = Command::new(env!("CARGO"));
        build.args([
            "build",
            "--quiet",
            "--package",
            "xdownloader",
            "--target-dir",
        ]);
        let built = build.arg(target).status();
        assert!(
            built.is_ok_and(|status| status.success()),
            "build the engine"
        );
    });
    path
}

/// A run of the tool with its folder `keep`; `mode` is the misbehaviour of the stand-in.
fn run(words: &[&str], keep: &Path, mode: &str) -> Output {
    tool()
        .args(["--keep", &keep.to_string_lossy()])
        .args(words)
        .env("FAKE_MODE", mode)
        .output()
        .expect("run the tool")
}

fn fake(words: &[&str], mode: &str) -> (Output, TempDir) {
    let keep = TempDir::new().expect("a folder");
    let mut all = vec![
        "--engine",
        FAKE,
        "--size",
        SMALL,
        "--longest",
        "100",
        "--wait",
        "20",
    ];
    all.extend_from_slice(words);
    (run(&all, keep.path(), mode), keep)
}

fn out(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n")
}

fn err(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n")
}

fn code(output: &Output) -> i32 {
    output.status.code().expect("an exit code")
}

fn kills(output: &Output) -> Vec<String> {
    out(output)
        .lines()
        .filter(|l| l.contains("kill at"))
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_same_seed_kills_the_real_engine_at_the_same_millisecond() {
    let program = engine();
    let program = program.to_string_lossy();
    // Both runs at once: they have their own folders and ports, and the test is shorter.
    let seen: Vec<Vec<String>> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..2)
            .map(|_| {
                scope.spawn(|| {
                    let keep = TempDir::new().expect("a folder");
                    let words = [
                        "--seed", "1", "--runs", "1", "--size", "4MB", "--engine", &program,
                    ];
                    let output = run(&words, keep.path(), "");
                    assert_eq!(code(&output), 0, "{}{}", out(&output), err(&output));
                    kills(&output)
                })
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("a run"))
            .collect()
    });
    assert_eq!(seen[0].len(), 1);
    assert_eq!(seen[0], seen[1]);
}

#[test]
fn a_writer_that_skips_a_block_is_found_and_its_logs_are_kept() {
    let (output, keep) = fake(&["--seed", "1", "--runs", "1"], "skip");
    assert_eq!(code(&output), 1, "{}", err(&output));
    let text = err(&output);
    assert!(text.contains("seed 1 run 1"), "{text}");
    assert!(text.contains("SHA-256"), "{text}");
    assert!(text.contains("/run-1"), "{text}");
    assert!(keep.path().join("run-1").join("engine.log").is_file());
    assert!(
        keep.path()
            .join("run-1")
            .join("home")
            .join("engine.json")
            .is_file()
    );
}

#[test]
fn right_files_end_with_0_and_leave_nothing_behind() {
    let (output, keep) = fake(&["--runs", "3"], "");
    assert_eq!(code(&output), 0, "{}", err(&output));
    assert_eq!(kills(&output).len(), 3);
    assert!(out(&output).contains("3 runs, every file is right"));
    assert_eq!(
        std::fs::read_dir(keep.path()).expect("the folder").count(),
        0
    );
}

#[test]
fn the_first_wrong_run_ends_the_test() {
    let (output, _keep) = fake(&["--runs", "5"], "skip");
    assert_eq!(code(&output), 1);
    assert_eq!(kills(&output).len(), 1);
}

#[test]
fn a_failed_download_after_the_kill_breaks_the_promise() {
    let (output, _keep) = fake(&[], "fail");
    assert_eq!(code(&output), 1);
    assert!(
        err(&output).contains("the download failed: disk.full"),
        "{}",
        err(&output)
    );
}

#[test]
fn a_download_that_never_ends_breaks_the_promise() {
    let (output, _keep) = fake(&["--wait", "1"], "hang");
    assert_eq!(code(&output), 1);
    assert!(
        err(&output).contains("did not end in time"),
        "{}",
        err(&output)
    );
}

#[test]
fn a_completed_download_without_a_file_breaks_the_promise() {
    let (output, _keep) = fake(&[], "nofile");
    assert_eq!(code(&output), 1);
    assert!(
        err(&output).contains("the file is missing"),
        "{}",
        err(&output)
    );
}

#[test]
fn an_engine_that_refuses_the_download_is_a_setup_error() {
    let (output, _keep) = fake(&[], "refuse");
    assert_eq!(code(&output), 2);
    assert!(
        err(&output).contains("refused the download: status 500"),
        "{}",
        err(&output)
    );
    let (output, _keep) = fake(&[], "garbage");
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("status 201"), "{}", err(&output));
}

#[test]
fn an_engine_that_does_not_start_is_a_setup_error() {
    let (output, _keep) = fake(&[], "exit");
    assert_eq!(code(&output), 2);
    assert!(
        err(&output).contains("ended at its start"),
        "{}",
        err(&output)
    );
    let (output, _keep) = fake(&[], "nokey");
    assert_eq!(code(&output), 2);
    assert!(err(&output).contains("made no key"), "{}", err(&output));
    let (output, _keep) = fake(&["--wait", "0"], "");
    assert_eq!(code(&output), 2);
    assert!(
        err(&output).contains("did not write engine.json in time"),
        "{}",
        err(&output)
    );
}

#[test]
fn a_missing_engine_program_is_a_setup_error() {
    let keep = TempDir::new().expect("a folder");
    let output = run(
        &["--engine", "no-such-program", "--runs", "1"],
        keep.path(),
        "",
    );
    assert_eq!(code(&output), 2);
    assert!(
        err(&output).contains("cannot start the engine program"),
        "{}",
        err(&output)
    );
}

#[test]
fn a_keep_folder_that_is_a_file_is_a_setup_error() {
    let folder = TempDir::new().expect("a folder");
    let file = folder.path().join("file");
    std::fs::write(&file, "").expect("a file");
    let output = run(&["--engine", FAKE, "--runs", "1"], &file, "");
    assert_eq!(code(&output), 2);
    assert!(
        err(&output).contains("cannot make the folder of the run"),
        "{}",
        err(&output)
    );
}

#[test]
fn wrong_words_print_the_usage_and_end_with_2() {
    let output = tool()
        .args(["--runs", "many"])
        .output()
        .expect("run the tool");
    assert_eq!(code(&output), 2);
    assert!(
        err(&output).contains("usage: crash-test"),
        "{}",
        err(&output)
    );
}

#[test]
fn two_runs_of_one_seed_one_after_the_other_both_end_with_the_right_file() {
    engine();
    let keep = TempDir::new().expect("a folder");
    let words = ["--seed", "7", "--runs", "1", "--size", SMALL];
    let first = run(&words, keep.path(), "");
    assert_eq!(code(&first), 0, "{}", err(&first));
    // What a run that was cut off leaves behind: the second run must not see it.
    let folder = keep
        .path()
        .join("run-1")
        .join("user")
        .join("Downloads")
        .join("Khác");
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("crash.bin"), b"of the first").expect("a file");
    let second = run(&words, keep.path(), "");
    assert_eq!(code(&second), 0, "{}", err(&second));
    let left = std::fs::read_dir(keep.path()).expect("the folder").count();
    assert_eq!(left, 0, "nothing of either run stays");
}
