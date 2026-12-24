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

const FULL_LCOV: &str = "SF:w/src/a.rs\nFN:3,run\nFNDA:2,run\nDA:3,2\nDA:4,2\nend_of_record\n";
const FULL_JSON: &str =
    r#"{"data":[{"files":[{"filename":"w/src/a.rs","branches":[[5,8,5,15,1,2,0,0,4]]}]}]}"#;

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
        "SF:w/src/a.rs\nDA:3,2\nDA:4,0\nend_of_record\n",
    );
    let json = write(&dir, "b.json", FULL_JSON);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("w/src/a.rs:4: line not run"));
}

#[test]
fn test_branch_ac2_only_true_side_names_condition_line() {
    let dir = scratch("branch");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let json = write(
        &dir,
        "b.json",
        r#"{"data":[{"files":[{"filename":"w/src/a.rs","branches":[[5,8,5,15,3,0,0,0,4]]}]}]}"#,
    );
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("w/src/a.rs:5: branch false side not run"));
}

#[test]
fn test_branch_true_side_missing() {
    let dir = scratch("branch-true");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let json = write(
        &dir,
        "b.json",
        r#"{"data":[{"files":[{"filename":"w/src/a.rs","branches":[[5,8,5,15,0,3,0,0,4]]}]}]}"#,
    );
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("w/src/a.rs:5: branch true side not run"));
}

#[test]
fn test_lower_limit_accepts_a_small_gap() {
    let dir = scratch("limit");
    let lcov = write(
        &dir,
        "l.lcov",
        "SF:w/src/a.rs\nDA:1,1\nDA:2,1\nDA:3,1\nDA:4,0\nend_of_record\n",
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

fn function(name: &str, count: u32, line: u32, column: u32) -> String {
    format!(
        r#"{{"name":"{name}","count":{count},"filenames":["w/src/a.rs"],"regions":[[{line},{column},{line},40,{count},0,0,0]]}}"#
    )
}

fn functions_json(copies: &[String]) -> String {
    format!(
        r#"{{"data":[{{"files":[],"functions":[{}]}}]}}"#,
        copies.join(",")
    )
}

fn branch_json(copies: &[&str]) -> String {
    format!(
        r#"{{"data":[{{"files":[{{"filename":"w/src/a.rs","branches":[{}]}}],"functions":[]}}]}}"#,
        copies.join(",")
    )
}

#[test]
fn test_function_never_called_names_file_and_line() {
    let dir = scratch("function");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let json = write(
        &dir,
        "b.json",
        &functions_json(&[function("idle", 0, 7, 1)]),
    );
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("w/src/a.rs:7: function idle not run"));
}

#[test]
fn test_function_name_is_readable() {
    let dir = scratch("demangle");
    let mangled = "_RNvCs7kIhzvQYowi_14coverage_check4main";
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let json = write(
        &dir,
        "b.json",
        &functions_json(&[function(mangled, 0, 7, 1)]),
    );
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert!(text(&out.stdout).contains("w/src/a.rs:7: function coverage_check::main not run"));
}

#[test]
fn test_function_run_in_one_copy_only_passes() {
    let dir = scratch("function-one-copy");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let copies = [
        function("a", 0, 7, 1),
        function("a", 3, 7, 1),
        function("a", 0, 7, 1),
    ];
    let json = write(&dir, "b.json", &functions_json(&copies));
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).contains("functions 100.00% (1 of 1 run)"));
}

#[test]
fn test_function_run_in_no_copy_fails_once() {
    let dir = scratch("function-no-copy");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let copies = [function("a", 0, 7, 1), function("a", 0, 7, 1)];
    let json = write(&dir, "b.json", &functions_json(&copies));
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(text(&out.stdout).matches("function a not run").count(), 1);
}

#[test]
fn test_closures_on_one_line_are_kept_apart_by_column() {
    let dir = scratch("function-columns");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let copies = [function("x", 2, 7, 1), function("y", 0, 7, 20)];
    let json = write(&dir, "b.json", &functions_json(&copies));
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("function y not run"));
}

#[test]
fn test_branch_run_in_one_copy_only_passes() {
    let dir = scratch("branch-one-copy");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let copies = [
        "[5,8,5,15,0,0,0,0,4]",
        "[5,8,5,15,2,0,0,0,4]",
        "[5,8,5,15,0,4,0,0,4]",
    ];
    let json = write(&dir, "b.json", &branch_json(&copies));
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).contains("branches 100.00% (2 of 2 run)"));
}

#[test]
fn test_branch_run_in_no_copy_fails_once() {
    let dir = scratch("branch-no-copy");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let copies = ["[5,8,5,15,1,0,0,0,4]", "[5,8,5,15,2,0,0,0,4]"];
    let json = write(&dir, "b.json", &branch_json(&copies));
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        text(&out.stdout)
            .matches("branch false side not run")
            .count(),
        1
    );
}

#[test]
fn test_two_conditions_on_one_line_are_kept_apart() {
    let dir = scratch("branch-columns");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let copies = ["[5,8,5,15,1,1,0,0,4]", "[5,20,5,30,1,0,0,0,4]"];
    let json = write(&dir, "b.json", &branch_json(&copies));
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("branches 75.00% (3 of 4 run)"));
}

#[test]
fn test_function_without_source_region_is_not_counted() {
    let dir = scratch("function-no-region");
    let lcov = write(&dir, "l.lcov", FULL_LCOV);
    let ghost = r#"{"name":"g","count":0,"filenames":["w/src/a.rs"],"regions":[]}"#;
    let json = write(&dir, "b.json", &functions_json(&[ghost.to_string()]));
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).contains("functions 100.00% (0 of 0 run)"));
}

const GAPS_UNDER_TESTS: &str = "SF:w/tests/common/mod.rs\nDA:3,0\nend_of_record\n";

#[test]
fn test_gaps_outside_src_are_not_reported() {
    let dir = scratch("outside-src");
    let lcov = write(&dir, "l.lcov", GAPS_UNDER_TESTS);
    let json = write(
        &dir,
        "b.json",
        r#"{"data":[{"files":[{"filename":"w/tests/common/mod.rs","branches":[[5,8,5,15,0,0,0,0,4]]}],"functions":[{"name":"double","count":0,"filenames":["w/tests/common/mod.rs"],"regions":[[7,1,7,40,0,0,0,0]]}]}]}"#,
    );
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(0));
    let shown = text(&out.stdout);
    assert!(shown.contains("lines 100.00% (0 of 0 run)"));
    assert!(shown.contains("functions 100.00% (0 of 0 run)"));
    assert!(shown.contains("branches 100.00% (0 of 0 run)"));
}

#[test]
fn test_gap_in_src_is_found_next_to_ignored_gap_under_tests() {
    let dir = scratch("src-and-tests");
    let lcov = write(
        &dir,
        "l.lcov",
        &format!("{GAPS_UNDER_TESTS}SF:w/src/a.rs\nDA:4,0\nend_of_record\n"),
    );
    let json = write(&dir, "b.json", FULL_JSON);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    let shown = text(&out.stdout);
    assert!(shown.contains("w/src/a.rs:4: line not run"));
    assert!(!shown.contains("tests/"));
}

#[test]
fn test_sources_of_other_packages_are_not_measured() {
    let dir = scratch("registry");
    let lcov = write(
        &dir,
        "l.lcov",
        "SF:/home/u/.cargo/registry/src/x/lib.rs\nDA:3,0\nend_of_record\n",
    );
    let json = write(&dir, "b.json", r#"{"data":[]}"#);
    assert_eq!(run(&[&lcov, &json, "--min", "100"]).status.code(), Some(0));
}

#[test]
fn test_windows_paths_are_slashed_and_other_packages_skipped() {
    let dir = scratch("windows");
    let lcov = write(
        &dir,
        "l.lcov",
        "SF:C:\\Users\\u\\.cargo\\registry\\src\\x\\lib.rs\nDA:3,0\nend_of_record\nSF:w\\src\\b.rs\nDA:8,0\nend_of_record\n",
    );
    let json = write(&dir, "b.json", r#"{"data":[]}"#);
    let out = run(&[&lcov, &json, "--min", "100"]);
    assert_eq!(out.status.code(), Some(1));
    let shown = text(&out.stdout);
    assert!(shown.contains("w/src/b.rs:8: line not run"));
    assert!(!shown.contains("lib.rs"));
}
