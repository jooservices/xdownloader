use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("coverage-check-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, file: &str, text: &str) -> String {
    let path = dir.join(file);
    fs::write(&path, text).unwrap();
    path.to_string_lossy().into_owned()
}

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_coverage-check"))
        .args(args)
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace('\\', "/")
}

const FULL_LCOV: &str = "SF:/w/src/a.rs\nFN:3,run\nFNDA:2,run\nDA:3,2\nDA:4,2\nend_of_record\n";
const FULL_JSON: &str =
    r#"{"data":[{"files":[{"filename":"/w/src/a.rs","branches":[[5,8,5,15,1,2,0,0,4]]}]}]}"#;

#[test]
fn test_full_coverage_ends_with_0() {
    let dir = scratch("full");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let json = write(&dir, "b.json", FULL_JSON);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).contains("lines 100.00%"));
}

#[test]
fn test_line_ac1_unreached_return_names_file_and_line() {
    let dir = scratch("line");
    let lcov = write(
        &dir,
        "l.lcov",
        "SF:/w/src/a.rs\nDA:3,2\nDA:4,0\nend_of_record\n",
    );
    let json = write(&dir, "b.json", FULL_JSON);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("/w/src/a.rs:4: line not run"));
}

#[test]
fn test_function_never_called_names_file_and_line() {
    let dir = scratch("function");
    let lcov = write(
        &dir,
        "l.lcov",
        "SF:/w/src/a.rs\nFN:7,idle\nFNDA:0,idle\nDA:7,1\nend_of_record\n",
    );
    let json = write(&dir, "b.json", FULL_JSON);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("/w/src/a.rs:7: function idle not run"));
}

#[test]
fn test_branch_ac2_only_true_side_names_condition_line() {
    let dir = scratch("branch");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let json = write(
        &dir,
        "b.json",
        r#"{"data":[{"files":[{"filename":"/w/src/a.rs","branches":[[5,8,5,15,3,0,0,0,4]]}]}]}"#,
    );
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("/w/src/a.rs:5: branch false side not run"));
}

#[test]
fn test_branch_true_side_missing() {
    let dir = scratch("branch-true");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let json = write(
        &dir,
        "b.json",
        r#"{"data":[{"files":[{"filename":"/w/src/a.rs","branches":[[5,8,5,15,0,3,0,0,4]]}]}]}"#,
    );
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("/w/src/a.rs:5: branch true side not run"));
}

#[test]
fn test_lower_limit_accepts_a_small_gap() {
    let dir = scratch("limit");
    let lcov = write(
        &dir,
        "l.lcov",
        "SF:/w/src/a.rs\nDA:1,1\nDA:2,1\nDA:3,1\nDA:4,0\nend_of_record\n",
    );
    let json = write(&dir, "b.json", FULL_JSON);
    assert_eq!(run(&[&lcov, &json, "--min", "75"]).status.code(), Some(0));
    assert_eq!(run(&[&lcov, &json, "--min", "76"]).status.code(), Some(1));
}

#[test]
fn test_empty_report_counts_as_full() {
    let dir = scratch("empty");
    let lcov = write(&dir, "l.lcov", "");
    let json = write(&dir, "b.json", r#"{"data":[]}"#);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn test_working_folder_is_cut_from_the_path() {
    let dir = scratch("cwd");
    let cwd = std::env::current_dir()
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    let lcov = write(
        &dir,
        "l.lcov",
        &format!("SF:{cwd}/src/a.rs\nDA:9,0\nend_of_record\n"),
    );
    let json = write(&dir, "b.json", FULL_JSON);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert!(
        text(&out.stdout)
            .lines()
            .any(|row| row == "src/a.rs:9: line not run")
    );
}

#[test]
fn test_usage_and_input_errors_end_with_2() {
    let dir = scratch("errors");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let bad = write(&dir, "bad.json", "not json");
    let json = write(&dir, "b.json", FULL_JSON);
    let missing = dir.join("none").to_string_lossy().into_owned();
    assert_eq!(run(&[]).status.code(), Some(2));
    assert_eq!(run(&[&lcov, &json, "--min", "x"]).status.code(), Some(2));
    assert_eq!(run(&[&lcov, &json, "--min"]).status.code(), Some(2));
    assert_eq!(run(&[&lcov, &json, "--other", "1"]).status.code(), Some(2));
    assert_eq!(
        run(&[&missing, &json, "--min", "100"]).status.code(),
        Some(2)
    );
    assert_eq!(run(&[&lcov, &bad, "--min", "100"]).status.code(), Some(2));
    assert_eq!(
        run(&[&lcov, &missing, "--min", "100"]).status.code(),
        Some(2)
    );
}

#[test]
fn test_function_name_is_readable() {
    let dir = scratch("demangle");
    let lcov = write(
        &dir,
        "l.lcov",
        "SF:/w/src/a.rs\nFN:7,_RNvCs7kIhzvQYowi_14coverage_check4main\nFNDA:0,_RNvCs7kIhzvQYowi_14coverage_check4main\nend_of_record\n",
    );
    let json = write(&dir, "b.json", FULL_JSON);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert!(text(&out.stdout).contains("/w/src/a.rs:7: function coverage_check::main not run"));
}
