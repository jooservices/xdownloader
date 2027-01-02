//! `Scanner::find` with the real environment of a process that has no browser.
use crate::helpers::code;
use std::path::Path;
use std::process::Command;
use xd_feature_grabber::Scanner;

const ROLE: &str = "XD_FIND_ROLE";

/// Runs as a separate process with an empty `PATH` and no `XD_TEST_BROWSER`.
#[test]
fn helper_find_without_a_browser() {
    if std::env::var_os(ROLE).is_none() {
        return;
    }
    let found = Scanner::find(None);
    let seen: Vec<String> = [
        "PATH",
        "XD_TEST_BROWSER",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "LOCALAPPDATA",
    ]
    .iter()
    .map(|name| format!("{name}={:?}", std::env::var_os(name)))
    .collect();
    let error = found
        .as_ref()
        .err()
        .unwrap_or_else(|| panic!("a browser was found: {found:?}; {seen:?}"));
    assert_eq!(code(error).0, "crawl.browser_missing");
}

#[test]
fn no_browser_at_all_is_crawl_browser_missing() {
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "find::helper_find_without_a_browser",
            "--nocapture",
        ])
        .env(ROLE, "1")
        .env("PATH", "")
        .env_remove("XD_TEST_BROWSER")
        // On Windows the search also reads these three places: point them where nothing is.
        .env("ProgramFiles", "no-such-folder")
        .env("ProgramFiles(x86)", "no-such-folder")
        .env("LOCALAPPDATA", "no-such-folder")
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn a_setting_that_is_a_folder_or_not_an_executable_is_crawl_browser_missing() {
    let folder = tempfile::tempdir().unwrap();
    let text = folder.path().join("notes.txt");
    std::fs::write(&text, "not a program").unwrap();
    for path in [folder.path(), text.as_path(), Path::new("/no/such/browser")] {
        let error = Scanner::find(Some(path)).expect_err("not a browser");
        assert_eq!(
            code(&error).0,
            "crawl.browser_missing",
            "{}",
            path.display()
        );
    }
}

#[test]
fn the_browser_of_the_computer_is_found_and_a_setting_with_it_is_used() {
    let found = std::env::var_os("XD_TEST_BROWSER").map(std::path::PathBuf::from);
    assert!(
        Scanner::find(None).is_ok(),
        "a browser is needed for the tests"
    );
    if let Some(path) = found {
        assert!(Scanner::find(Some(&path)).is_ok());
    }
}
