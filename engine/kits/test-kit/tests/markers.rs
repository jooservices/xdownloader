use std::fs;
use std::path::{Path, PathBuf};

use xd_test_kit::{assert_absent, assert_text_absent};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("xd-test-kit-{}-{name}", std::process::id()));
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).expect("create folder");
    dir
}

fn write(dir: &Path, relative: &str, bytes: &[u8]) {
    let path = dir.join(relative);
    fs::create_dir_all(path.parent().expect("parent")).expect("create parents");
    fs::write(path, bytes).expect("write file");
}

#[test]
fn test_folder_without_markers_passes() {
    let dir = folder("clean");
    write(&dir, "a.log", b"disk full");
    write(&dir, "sub/deep/b.log", b"all fine");
    assert_absent(&["MARK1", "MARK2"], &dir);
    fs::remove_dir_all(&dir).ok();
}

#[test]
fn test_empty_folder_and_no_markers_pass() {
    let dir = folder("empty");
    assert_absent(&["MARK1"], &dir);
    write(&dir, "a.log", b"MARK1");
    assert_absent(&[], &dir);
    fs::remove_dir_all(&dir).ok();
}

#[test]
#[should_panic(expected = "MARK2")]
fn test_marker_in_a_top_file_fails() {
    let dir = folder("top");
    write(&dir, "a.log", b"x MARK2 y");
    assert_absent(&["MARK1", "MARK2"], &dir);
}

#[test]
#[should_panic(expected = "sub/deep/b.log")]
fn test_marker_in_a_nested_file_fails_and_names_the_path_with_slashes() {
    let dir = folder("nested");
    write(&dir, "sub/deep/b.log", b"x MARK1 y");
    assert_absent(&["MARK1"], &dir);
}

#[test]
#[should_panic(expected = "MARK1")]
fn test_marker_in_a_file_name_fails() {
    let dir = folder("name");
    write(&dir, "sub/report-MARK1.txt", b"nothing");
    assert_absent(&["MARK1"], &dir);
}

#[test]
#[should_panic(expected = "MARK1")]
fn test_marker_in_a_folder_name_fails() {
    let dir = folder("dirname");
    write(&dir, "MARK1/x.txt", b"nothing");
    assert_absent(&["MARK1"], &dir);
}

#[test]
fn test_a_single_file_can_be_the_place() {
    let dir = folder("single");
    write(&dir, "a.log", b"clean");
    assert_absent(&["MARK1"], &dir.join("a.log"));
    fs::remove_dir_all(&dir).ok();
}

#[test]
#[should_panic(expected = "MARK1")]
fn test_a_single_file_with_a_marker_fails() {
    let dir = folder("single-bad");
    write(&dir, "a.log", b"MARK1");
    assert_absent(&["MARK1"], &dir.join("a.log"));
}

#[test]
fn test_binary_files_are_searched_too() {
    let dir = folder("binary");
    write(&dir, "a.bin", &[0xff, 0x00, 0xfe]);
    assert_absent(&["MARK1"], &dir);
    fs::remove_dir_all(&dir).ok();
}

#[test]
#[should_panic(expected = "MARK1")]
fn test_marker_inside_binary_bytes_fails() {
    let dir = folder("binary-bad");
    write(&dir, "a.bin", b"\xff\x00MARK1\xfe");
    assert_absent(&["MARK1"], &dir);
}

#[test]
#[should_panic(expected = "cannot read")]
fn test_missing_place_fails() {
    assert_absent(
        &["MARK1"],
        &std::env::temp_dir().join("xd-test-kit-does-not-exist"),
    );
}

#[test]
fn test_text_without_markers_passes() {
    assert_text_absent(&["MARK1"], "disk full, 5 bytes missing");
    assert_text_absent(&[], "MARK1");
}

#[test]
#[should_panic(expected = "MARK1")]
fn test_text_with_a_marker_fails() {
    assert_text_absent(&["MARK1"], "a MARK1 b");
}
